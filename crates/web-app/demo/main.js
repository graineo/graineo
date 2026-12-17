// Page of graineo's browser version (main thread, a thin shell): transfers the canvas to the interface worker, starts the engine
// (wasm threads) and the I/O worker, forwards input events, opens the folder picker and saves exports as downloads.
// Nothing leaves the computer: the page only reads the chosen folder; the local server only serves these files.
'use strict';
const q = new URLSearchParams(location.search);
// test routes and parameters (?folder=, ?test=opfs, ?files=, ?probe=, ?threads=) only for a page served from this
// computer; a published page ignores them
const LOCAL = ['127.0.0.1', 'localhost'].includes(location.hostname);
const testRoute = (name) => (LOCAL ? q.get(name) : null);
const canvas = document.getElementById('app');
const msgEl = document.getElementById('msg');
const T0 = performance.now();
const demo = (window.__demo = { log: [], metrics: {}, exports: [], downloads: [], io: [], film: [], ready: false, t0: T0 });
const log = (s) => { demo.log.push(`${((performance.now() - T0) / 1000).toFixed(2)} ${s}`); console.log(s); };
const esc = (t) => String(t).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const de = /^de\b/i.test(navigator.language || '');
document.title = de ? 'graineo · Vorschau im Browser' : 'graineo · browser preview';
// error page: what happened (`html`), optionally the technical details (panic message, place, calls), and "reload"
function fatal(html, details) {
  demo.fatal = { html, details };
  const more = details ? `<pre class="details">${esc(details)}</pre>` : '';
  msgEl.innerHTML = `<div>${html}${more}<div><button id="reload" type="button">${de ? 'Neu laden' : 'Reload'}</button></div></div>`;
  document.getElementById('probe').style.display = 'none';
  msgEl.style.display = 'flex'; canvas.style.display = 'none'; showPickButton(false);
  document.getElementById('reload').addEventListener('click', () => location.reload());
}


function leb(b, i) { let r = 0, s = 0, x; do { x = b[i++]; r += (x & 0x7f) * 2 ** s; s += 7; } while (x & 0x80); return [r, i]; }
// memory limits the module imports (shared memory must be created with them)
function memoryLimits(b) {
  let i = 8;
  while (i < b.length) { // b may be only the head of the module: the import section comes early
    const id = b[i++]; let size; [size, i] = leb(b, i); const end = i + size;
    if (id === 2) {
      let n; [n, i] = leb(b, i);
      for (let k = 0; k < n; k++) {
        for (let s = 0; s < 2; s++) { let l; [l, i] = leb(b, i); i += l; }
        const t = b[i++];
        if (t === 2) { const fl = b[i++]; let min, max; [min, i] = leb(b, i); if (fl & 1) [max, i] = leb(b, i); return { min, max }; }
        if (t === 0) { [, i] = leb(b, i); } else if (t === 1) { i++; const fl = b[i++]; [, i] = leb(b, i); if (fl & 1) [, i] = leb(b, i); } else if (t === 3) { i += 2; }
      }
    }
    i = end;
  }
}

let uiWorker, ioWorker;
const toUi = (m, transfer) => uiWorker && uiWorker.postMessage(m, transfer || []);

// ---------------------------------------------------------------- engine: shared memory, thread workers
// The live values the interface shares with the core outlive a core: a restarted core takes over the same table.
// Everything else belongs to one core – memory, workers, open files and the frame slot: a worker of a replaced core
// can still run for a moment after terminate() (woken from Atomics.wait) and must not take a frame meant for the new
// one.
const shared = {
  cellBuf: new SharedArrayBuffer(8 * 4096), // live values (engine::cell): 4096 slots of 64 bits, the interface allocates them
};
// one frame interface → engine (jobs; pixels of a few jobs): [0] state (1 = a frame is there), [1] length
const frameSlot = () => ({ cmdCtl: new Int32Array(new SharedArrayBuffer(8)), cmdBuf: new SharedArrayBuffer(64 << 20) });
let core = null; // { gen, workers: [] }
let coreGen = 0;
// module: compiled by probe.js while it arrived; head: its first bytes (the import section with the memory limits)
async function startEngine(threads, module, head, url, film, testEnv) {
  const gen = ++coreGen;
  if (gen === 1) {
    demo.engineLoad = { url, loadMs: performance.now() - T0 };
    log(`engine ${url} loaded and compiled after ${(performance.now() - T0).toFixed(0)} ms`);
  }
  const lim = memoryLimits(head);
  if (!lim) throw new Error('engine package: no memory import found');
  let mem;
  try {
    mem = new WebAssembly.Memory({ initial: lim.min, maximum: lim.max, shared: true });
  } catch (x) {
    // the browser could not reserve the engine's address space (4 GB): a page that says so instead of a raw RangeError
    fatal(`<b>graineo</b><br><br>${de ? 'Zu wenig Arbeitsspeicher: Der Rechenkern braucht bis zu 4 GB. Andere Tabs oder Programme schließen und neu laden.' : 'Not enough memory: the computing core needs up to 4 GB. Close other tabs or programs and reload.'}`, String(x));
    throw x;
  }
  demo.memory = mem;
  ioWorker.postMessage({ mem, core: gen });
  const tidCounter = new Int32Array(new SharedArrayBuffer(4)); tidCounter[0] = 1;
  const sleepCell = new Int32Array(new SharedArrayBuffer(4));
  const { cmdCtl, cmdBuf } = frameSlot();
  const { cellBuf } = shared;
  const env = ['GRAINEO_DATA_DIR=/data', 'GRAINEO_NO_XMP=1', 'GRAINEO_GPU=0', 'GRAINEO_NO_DISK_CACHE=1', `RAYON_NUM_THREADS=${threads}`, `GRAINEO_X3F_DECODE_THREADS=${threads}`, `GRAINEO_CORES=${threads}`, 'TMPDIR=/tmp'];
  if (testRoute('env')) env.push(...testRoute('env').split(';')); // measurements, e.g. ?env=X3F_SPP_TIMING=1 (local only)
  if (testEnv) env.push(...testEnv); // test hooks of the first core only (a restarted core must not crash again)
  if (film) {
    // the film data: a read-only tree of the I/O worker, fetched file by file when a film is used (io-worker.js)
    env.push('GRAINEO_FILM_DATA=/film');
    // test hook (?filmfail=<path prefix>, local only): fetches of those film files fail until the interface asks to try again
    ioWorker.postMessage({ film: { base: `pkg/${film.dir}/`, files: film.files, fail: testRoute('filmfail') || '' } });
  }
  if (q.has('log')) env.push('GRAINEO_LOG=1'); // the engine's trace log in the page log (console)
  const base = { mem, module, args: ['engine-worker'], env, tidCounter, sleepCell, cmdCtl, cellBuf };
  const idle = [];
  const me = { gen, workers: [], cmdCtl, cmdBuf };
  core = me;
  const make = () => {
    const w = new Worker('engine-worker.js');
    me.workers.push(w);
    const ch = new MessageChannel();
    const ioCtl = new Int32Array(new SharedArrayBuffer(32));
    ioWorker.postMessage({ port: ch.port2, ctl: ioCtl, core: gen }, [ch.port2]);
    w.onmessage = (e) => {
      if (core !== me) return; // a worker of a core that was replaced
      const m = e.data;
      if (m.out !== undefined) for (const l of m.out.split('\n')) if (l) log('engine: ' + l);
      if (m.spawn !== undefined) { const t = idle.pop() || make(); t.postMessage({ thread: m.spawn, arg: m.arg }); }
      if (m.idle) idle.push(w);
      if (m.took) toUi({ took: true });
      if (m.frame !== undefined) toUi({ frame: m.frame }, [m.frame]);
      if (m.running) { log(`engine ${gen} running`); if (gen > 1) toUi({ engineRunning: true }); }
      // a thread of the core aborted (wasm has no unwinding: the locks it held stay taken) or its main loop ended:
      // the core is not trusted any more, a new one takes over
      if (m.trap) engineStopped(`thread trap: ${m.trap}`);
      if (m.done !== undefined) engineStopped(`main loop ended (${m.done})`, m.trap);
    };
    w.postMessage({ init: { ...base, ioPort: ch.port1, ioCtl, cmdBuf } }, [ch.port1]);
    demo.workers = me.workers.length;
    return w;
  };
  // pre-started: the rayon pool, the decoder threads of x3f and the background base each take workers; starting a
  // worker later costs its start-up in the middle of opening a photo
  for (let k = 0; k < 2 * threads + 4; k++) idle.push(make());
  make().postMessage({ main: true });
  return me;
}

// ---------------------------------------------------------------- engine restart
// A core whose thread aborted is replaced by a new one: its workers end, the I/O worker forgets its open files, the
// interface drops the frames still queued for it, ends the jobs it waited for (or sends them again) and opens its
// photos again (crates/app/src/core_restart.rs). The edits live in the interface and in the browser's storage, not in
// the core. More than RESTART_MAX restarts within RESTART_WINDOW_MS: the error page (something fails every time).
const RESTART_MAX = 3, RESTART_WINDOW_MS = 120000;
const restarts = [];
let engineArgs = null; // what startEngine needs again
function engineStopped(why, trap) {
  if (!core) return;
  const old = core;
  core = null;
  log(`engine ${old.gen} stopped: ${why}`);
  for (const w of old.workers) w.terminate();
  const now = performance.now();
  while (restarts.length && now - restarts[0] > RESTART_WINDOW_MS) restarts.shift();
  restarts.push(now);
  (demo.restarts ||= []).push({ t: (now - T0) / 1000, why });
  if (restarts.length > RESTART_MAX) {
    fatal(`<b>graineo</b><br><br>${de ? 'Der Rechenkern wurde wiederholt beendet.' : 'The computing core stopped repeatedly.'}`, trap || why);
    return;
  }
  // the core's half of the live values (its mirrors) belongs to the old core
  new BigInt64Array(shared.cellBuf).fill(0n, 4096 / 2);
  startEngine(...engineArgs)
    // the interface drops the frames queued for the old core and writes to the new core's slot from now on
    .then((me) => toUi({ engineRestart: { cmdCtl: me.cmdCtl, cmdBuf: me.cmdBuf } }))
    .catch((x) => { log('engine restart: ' + x); fatal(`<b>graineo</b><br><br>${de ? 'Der Rechenkern konnte nicht neu gestartet werden.' : 'The computing core could not be restarted.'}`, String(x)); });
}

// ---------------------------------------------------------------- exports: files the engine wrote to /downloads
function saveDownload(name, bytes) {
  const url = URL.createObjectURL(new Blob([bytes]));
  const a = document.createElement('a');
  a.href = url; a.download = name.split('/').pop();
  document.body.appendChild(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
  demo.downloads.push({ name, bytes: bytes.length });
  log(`download ${name}: ${(bytes.length / 1e6).toFixed(2)} MB`);
}

// ---------------------------------------------------------------- folder: picker, file input or drag & drop
// The app asks for a folder (worker → page, `pick`). That request arrives after a worker round trip and a frame,
// outside the click that caused it. Browsers differ in what they still allow then:
// - Chrome/Edge (showDirectoryPicker): a recent click ("transient activation", seconds) is enough; when it has
//   expired anyway the picker throws, and the page's own panel asks for a click that opens it directly.
// - Firefox (no showDirectoryPicker, <input webkitdirectory>): input.click() is allowed under transient activation.
// - Safari: input.click() on a file input works only while the click event itself is dispatched; called later it is
//   ignored silently (no dialog, no error, no 'cancel'), even though navigator.userActivation.isActive is still true.
// So without showDirectoryPicker the page always shows its panel ("Ordner wählen …", a real DOM button whose own
// click opens the file input) and tries input.click() at the same time: where the browser allows it (Firefox) the
// dialog opens over the panel and the panel goes away with its answer; where not (Safari) the panel is the way.
// The answer goes back to the app: a folder (`mounted`) or "cancelled" (`pickCancelled`), so the app's dialog never
// stays open without an answer. Folders and photos can also be dropped onto the page (all browsers).
const pickPanel = document.getElementById('pickpanel');
const pickBtn = document.getElementById('pickbtn');
const pickCancel = document.getElementById('pickcancel');
const pickText = document.getElementById('picktext');
const sim = (testRoute('probe') || '').split(',');
// ?probe=nopicker: behave like a browser without the folder dialog (Safari, Firefox) to test the file-input fallback;
// ?probe=nopicker,strict: also like Safari's activation rule (the input opens only inside the page's own click)
const noPicker = !window.showDirectoryPicker || sim.includes('nopicker');
const strictActivation = sim.includes('strict');
const dirInput = document.getElementById('dirpick');
const T = de ? {
  title: 'Ordner wählen', choose: 'Ordner wählen …', cancel: 'Abbrechen',
  readOnly: 'In diesem Browser werden Ordner nur gelesen. Änderungen (Sterne, Bearbeitungen) speichert graineo im Browser.',
  drop: 'Ordner oder Fotos lassen sich auch ins Fenster ziehen.',
  again: 'Der Browser öffnet den Ordnerdialog nur direkt nach einem Klick.',
  dropHere: 'Ordner oder Fotos hier ablegen', dropped: 'Abgelegte Fotos',
} : {
  title: 'Choose a folder', choose: 'Choose folder …', cancel: 'Cancel',
  readOnly: 'In this browser folders are read only. graineo keeps changes (stars, edits) in the browser.',
  drop: 'You can also drag folders or photos into the window.',
  again: 'The browser opens the folder dialog only right after a click.',
  dropHere: 'Drop folders or photos here', dropped: 'Dropped photos',
};
document.getElementById('picktitle').textContent = T.title;
pickBtn.textContent = T.choose;
pickCancel.textContent = T.cancel;
const pickOpen = () => pickPanel.style.display === 'flex';
function showPickButton(show, why) {
  if (show) pickText.textContent = why || '';
  pickPanel.style.display = show ? 'flex' : 'none';
  if (show) pickBtn.focus();
}
// every way a folder request ends without a folder: the app's dialog ends like "Abbrechen"
function pickCancelled(why) {
  showPickButton(false);
  log(`folder chooser: cancelled (${why})`);
  toUi({ pickCancelled: true });
}
// Whether a trusted input event (click, key) is being dispatched right now – what Safari requires for a file input.
// A worker message is an event too (`window.event` is the MessageEvent then), but no user gesture.
const GESTURES = new Set(['click', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'keydown', 'keyup', 'touchend']);
const inGesture = () => !!(window.event && window.event.isTrusted && GESTURES.has(window.event.type));
// test evidence (window.__demo.pickCalls): where input.click() ran, and whether a user gesture was being dispatched
function openInput(via) {
  const gesture = inGesture();
  (demo.pickCalls ||= []).push({ via, gesture, event: window.event ? window.event.type : null, active: navigator.userActivation?.isActive ?? null });
  if (strictActivation && !gesture) return; // like Safari: ignored without a word
  dirInput.value = ''; // choosing the same folder again fires 'change' again
  dirInput.click();
}
async function pickFolder(fromButton) {
  if (noPicker) {
    if (fromButton) {
      showPickButton(false);
      openInput('button');
    } else {
      showPickButton(true, `${T.readOnly} ${T.drop}`);
      openInput('app');
    }
    return;
  }
  showPickButton(false);
  try {
    // read only, unless the app writes sidecars next to the photos (then the browser asks for write access once)
    const handle = await window.showDirectoryPicker({ id: 'graineo-demo', mode: writeSidecars ? 'readwrite' : 'read' });
    mountHandle(handle, fromButton ? 'button' : 'app');
  } catch (x) {
    log('picker: ' + x.name + ' ' + x.message);
    // no user gesture left (SecurityError / NotAllowedError): offer the page's own button; AbortError = cancelled
    if (x.name !== 'AbortError') showPickButton(true, T.again);
    else pickCancelled('dialog');
  }
}
function mountHandle(handle, via) {
  lastHandle = handle;
  rememberFolder(handle);
  demo.picked = { name: handle.name, via };
  log(`picker: chose ${handle.name} (${via})`);
  ioWorker.postMessage({ mount: { handle, name: handle.name } });
}
pickBtn.addEventListener('click', () => pickFolder(true));
pickCancel.addEventListener('click', () => pickCancelled('panel'));
// the file input's own dialog was dismissed (Chrome 113+, Firefox 91+, Safari 16.4+)
dirInput.addEventListener('cancel', () => pickCancelled('dialog'));

// Drag & drop: folders and photos from the Finder/Explorer. The entries must be taken inside the drop event
// (DataTransfer is emptied afterwards); folders are read with webkitGetAsEntry (all browsers, read only). Chrome/Edge
// also give a directory handle (getAsFileSystemHandle): one dropped folder then behaves like a chosen one (write
// access, "open again").
const dropHint = document.getElementById('drophint');
dropHint.textContent = T.dropHere;
let dragDepth = 0;
const hasFiles = (e) => [...(e.dataTransfer?.types || [])].includes('Files');
window.addEventListener('dragenter', (e) => { if (!hasFiles(e)) return; e.preventDefault(); dragDepth++; dropHint.style.display = 'flex'; });
window.addEventListener('dragleave', (e) => { if (!hasFiles(e)) return; if (--dragDepth <= 0) { dragDepth = 0; dropHint.style.display = 'none'; } });
window.addEventListener('dragover', (e) => { if (!hasFiles(e)) return; e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; });
window.addEventListener('drop', (e) => {
  if (!hasFiles(e)) return;
  e.preventDefault();
  dragDepth = 0; dropHint.style.display = 'none';
  showPickButton(false);
  const items = [...e.dataTransfer.items].filter((i) => i.kind === 'file');
  const handles = !noPicker && items.length === 1 && items[0].getAsFileSystemHandle ? items[0].getAsFileSystemHandle() : null;
  const entries = items.map((i) => (i.webkitGetAsEntry ? i.webkitGetAsEntry() : null)).filter(Boolean);
  const loose = entries.length ? null : [...e.dataTransfer.files];
  dropped(handles, entries, loose).catch((x) => log('drop: ' + x));
});
const DROP_MAX = 20000; // as io-worker.js MAX_ENTRIES: a whole disk dropped by mistake must not block the page
async function dropped(handlePromise, entries, loose) {
  const handle = handlePromise && (await handlePromise.catch(() => null));
  if (handle && handle.kind === 'directory') return mountHandle(handle, 'drop');
  const files = [], rels = [];
  const fileOf = (entry) => new Promise((res, rej) => entry.file(res, rej));
  const walk = async (entry, rel) => {
    if (files.length >= DROP_MAX || entry.name.startsWith('.')) return;
    if (entry.isFile) { files.push(await fileOf(entry)); rels.push(rel); return; }
    const reader = entry.createReader();
    for (;;) { // readEntries answers in batches (Chrome: 100) until an empty one
      const batch = await new Promise((res, rej) => reader.readEntries(res, rej));
      if (!batch.length || files.length >= DROP_MAX) break;
      for (const c of batch) await walk(c, rel ? `${rel}/${c.name}` : c.name);
    }
  };
  let name = T.dropped;
  if (entries.length === 1 && entries[0].isDirectory) {
    name = entries[0].name; // one folder: it is the folder, its contents relative to it
    await walk(entries[0], '');
  } else if (entries.length) {
    for (const en of entries) await walk(en, en.name);
  } else {
    for (const f of loose || []) { files.push(f); rels.push(f.name); }
  }
  demo.picked = { name, via: 'drop', files: files.length };
  log(`drop: ${name}, ${files.length} files`);
  if (files.length) ioWorker.postMessage({ mount: { files, rels, name } });
}

// ---------------------------------------------------------------- the browser's storage (io-worker.js, "storage")
// The interface hands every change of its settings and of sidecars to the page (frame ops `{persist}`); the I/O worker
// keeps them in the origin-private file system and, with "XMP neben die Fotos schreiben", in the chosen folder.
let writeSidecars = false; // the app's switch (op `{sidecars}`); without showDirectoryPicker there is no write access
let lastHandle = null; // the folder chosen with the dialog (write access is asked for on it)
const writeBtn = document.createElement('button');
writeBtn.type = 'button';
writeBtn.id = 'writebtn';
writeBtn.textContent = de ? 'Schreibzugriff auf den Ordner erlauben …' : 'Allow writing to the folder …';
document.body.append(writeBtn);
// the look of #pickbtn (index.html), without touching the page's style sheet
Object.assign(writeBtn.style, { position: 'fixed', left: '50%', top: '50%', transform: 'translate(-50%, -50%)', zIndex: 2, font: '13px "IBM Plex Mono", ui-monospace, monospace', color: '#1a1408', background: '#d9b25f', border: '0', padding: '10px 18px', display: 'none' });
// ask for write access to the chosen folder; the browser shows its question only inside a user gesture: the click on
// the app's switch is usually still fresh, otherwise the page's own button asks for the click
async function requestWrite(fromButton) {
  if (!lastHandle || !writeSidecars) return;
  writeBtn.style.display = 'none';
  let state = await lastHandle.queryPermission({ mode: 'readwrite' }).catch(() => 'denied');
  if (state !== 'granted' && (fromButton || navigator.userActivation?.isActive)) state = await lastHandle.requestPermission({ mode: 'readwrite' }).catch(() => 'denied');
  log(`write access to ${lastHandle.name}: ${state}`);
  if (state === 'granted') ioWorker.postMessage({ grant: lastHandle });
  else if (!fromButton) writeBtn.style.display = 'block';
  else toUi({ storeEvent: { error: { what: 'folder', name: 'NotAllowedError', msg: 'write access refused' } } });
}
writeBtn.addEventListener('click', () => requestWrite(true));

// The folder chosen last (its handle in IndexedDB): after reloading, one click opens it again – the browser asks for
// permission once more (it needs the click), the edits kept in the browser are there at once.
const IDB = { db: 'graineo', store: 'handles', key: 'lastFolder' };
function idb(mode, f) {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(IDB.db, 1);
    open.onupgradeneeded = () => open.result.createObjectStore(IDB.store);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction(IDB.store, mode);
      const req = f(tx.objectStore(IDB.store));
      tx.oncomplete = () => { resolve(req && req.result); open.result.close(); };
      tx.onerror = () => { reject(tx.error); open.result.close(); };
    };
  });
}
function rememberFolder(handle) { idb('readwrite', (st) => st.put(handle, IDB.key)).catch((x) => log('remember folder: ' + x)); }
const reopenBtn = document.createElement('button');
reopenBtn.type = 'button';
reopenBtn.id = 'reopenbtn';
Object.assign(reopenBtn.style, { position: 'fixed', left: '50%', bottom: '64px', transform: 'translateX(-50%)', zIndex: 2, font: '13px "IBM Plex Mono", ui-monospace, monospace', color: '#e6e6e6', background: '#262626', border: '1px solid #5a5a5a', padding: '8px 16px', display: 'none' });
document.body.append(reopenBtn);
let reopenHandle = null;
async function offerReopen() {
  if (noPicker) return;
  reopenHandle = await idb('readonly', (st) => st.get(IDB.key)).catch(() => null);
  if (!reopenHandle) return;
  reopenBtn.textContent = de ? `„${reopenHandle.name}“ wieder öffnen` : `Open “${reopenHandle.name}” again`;
  reopenBtn.style.display = 'block';
}
reopenBtn.addEventListener('click', async () => {
  reopenBtn.style.display = 'none';
  const mode = writeSidecars ? 'readwrite' : 'read';
  const state = await reopenHandle.requestPermission({ mode }).catch(() => 'denied');
  log(`reopen ${reopenHandle.name}: ${state}`);
  if (state !== 'granted') return;
  lastHandle = reopenHandle;
  demo.picked = { name: reopenHandle.name, via: 'reopen' };
  ioWorker.postMessage({ mount: { handle: reopenHandle, name: reopenHandle.name } });
});
function pageOp(op) {
  if (op.persist) ioWorker.postMessage({ persist: op.persist });
  if (op.sidecars !== undefined) { writeSidecars = !!op.sidecars && !noPicker; ioWorker.postMessage({ inFolder: writeSidecars }); if (writeSidecars) requestWrite(false); else writeBtn.style.display = 'none'; }
  if (op.clearData) ioWorker.postMessage({ clearStore: true });
  if (op.filmRetry) ioWorker.postMessage({ filmRetry: true });
  if (op.zipSidecars) ioWorker.postMessage({ zipSidecars: op.zipSidecars });
  if (op.restoreBackup) chooseBackup(op.restoreBackup);
  if (op.openUrl) openLink(op.openUrl);
  if (op.persistStorage) askPersistence();
}
// Keeping the browser's storage (crates/app/src/browser.rs, ask_persistence): at the first edit kept in the browser the
// interface asks once to make the storage persistent (Chrome/Edge decide by themselves, Firefox shows a dialog); the
// answer, and the state when a folder is mounted, go back to the folder menu ("Dauerhaft gespeichert").
function reportPersistence(asked) {
  if (!navigator.storage || !navigator.storage.persisted) return;
  const call = asked && navigator.storage.persist ? navigator.storage.persist() : navigator.storage.persisted();
  call.then((persisted) => { log(`storage persistent: ${persisted}${asked ? ' (asked)' : ''}`); toUi({ storeEvent: { persisted: !!persisted, asked } }); })
    .catch((x) => log(`storage persist: ${x}`));
}
function askPersistence() { reportPersistence(true); }
// "Sicherung wiederherstellen …": the browser's file dialog (inside the click on the app's menu item, which is still a
// fresh user gesture) for the backup ZIP or .xmp files; the I/O worker puts them into the folder's copies and reads the
// folder again (io-worker.js, restoreBackup)
const backupInput = document.createElement('input');
backupInput.type = 'file';
backupInput.accept = '.zip,.xmp';
backupInput.multiple = true;
backupInput.style.display = 'none';
document.body.append(backupInput);
let backupFolder = null;
function chooseBackup(folder) {
  backupFolder = folder;
  backupInput.value = '';
  backupInput.click();
}
backupInput.addEventListener('change', () => {
  const files = [...backupInput.files];
  log(`restore backup into ${backupFolder}: ${files.map((f) => f.name).join(', ')}`);
  if (files.length && backupFolder) ioWorker.postMessage({ restore: { folder: backupFolder, files } });
});
// a link of the interface (privacy notice, source code, support): a new tab, only http(s); relative to the page
function openLink(url) {
  // "source:" = the source of this very package (manifest.source.url); the tab opens at once (popup blockers), the
  // address follows when the manifest is read
  if (url === 'source:') {
    const w = window.open('about:blank', '_blank');
    if (!w) { log('link blocked by the browser: source code'); return; }
    w.opener = null;
    fetch('pkg/manifest.json', { cache: 'no-cache' }).then((r) => r.json()).then((m) => {
      const s = m && m.source && m.source.url;
      w.location.href = /^https:\/\//.test(s || '') ? s : 'pkg/SOURCE.txt';
    }).catch(() => { w.location.href = 'pkg/SOURCE.txt'; });
    return;
  }
  let u;
  try { u = new URL(url, location.href); } catch (_) { return; }
  if (u.protocol !== 'https:' && u.protocol !== 'http:') return;
  // (with 'noopener' window.open always returns null, so cut the opener by hand to notice a blocked popup)
  const w = window.open(u.href, '_blank');
  if (w) w.opener = null; else log(`link blocked by the browser: ${u.href}`);
}
dirInput.addEventListener('change', (e) => {
  showPickButton(false);
  const files = [...e.target.files];
  const name = files.length ? (files[0].webkitRelativePath || '').split('/')[0] : '';
  demo.picked = { name, via: 'input' };
  log(`file input: ${name}, ${files.length} files`);
  ioWorker.postMessage({ mount: { files, name } });
});

// automated tests (?test=opfs): the photos of the local work folder are copied into the origin-private file system
// and mounted through its directory handle – the same FileSystemDirectoryHandle API as the picker returns
async function mountTestFolder() {
  const list = (testRoute('files') || '').split(',').filter(Boolean);
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle('graineo-demo-test', { create: true });
  // names may carry subfolders ("Tag 1/a.jpg"): the same folders are made in the test folder
  for (const rel of list) {
    const parts = rel.split('/').filter(Boolean);
    const name = parts.pop();
    let sub = dir;
    for (const p of parts) sub = await sub.getDirectoryHandle(p, { create: true });
    let have = null;
    try { have = await (await sub.getFileHandle(name)).getFile(); } catch (_) { /* not yet copied */ }
    const resp = await fetch('/w/' + parts.concat(name).map(encodeURIComponent).join('/'));
    const size = Number(resp.headers.get('Content-Length'));
    if (have && have.size === size) { resp.body.cancel(); continue; }
    const w = await (await sub.getFileHandle(name, { create: true })).createWritable();
    await resp.body.pipeTo(w);
  }
  ioWorker.postMessage({ mount: { handle: dir, name: 'Testordner (OPFS)' } });
}

// test route ?folder=<absolute path> (only for a page from this computer): the photos of that local folder, listed and
// read through the demo server (server.py, read only), mounted like a chosen folder – no folder dialog
async function mountLocalFolder(path) {
  const q2 = `folder=${encodeURIComponent(path)}`;
  const r = await fetch(`/local/list?${q2}`);
  if (!r.ok) { log(`folder ${path}: ${r.status} ${r.statusText}`); return; }
  const list = await r.json();
  const remote = list.files.map((f) => ({ ...f, url: `/local/file?${q2}&name=${encodeURIComponent(f.name)}` }));
  demo.picked = { name: list.folder, via: 'folder' };
  ioWorker.postMessage({ mount: { remote, name: list.folder } });
}

// A browser where the web version runs worse than in Chrome/Edge, by feature detection (probe.js), not by its name:
// no Relaxed SIMD (the slower engine package) or no folder access (folders only read through a file list). The
// interface says it once (crates/app/src/web_folder_note.rs).
function browserWeaker() {
  const p = window.__probeResult;
  return !!(p && p.res) && (!p.res.relaxed || (p.minor || []).includes('picker'));
}

// a short note of the page at the bottom right while a large folder is read (and when reading stopped at the limit);
// `null` hides it, `ms` > 0 hides it after that time
let noteTimer = 0;
function folderNote(text, ms) {
  const el = document.getElementById('probe-toast');
  clearTimeout(noteTimer);
  el.textContent = text || '';
  el.style.display = text ? 'block' : 'none';
  if (text && ms) noteTimer = setTimeout(() => { el.style.display = 'none'; }, ms);
}

// ---------------------------------------------------------------- input → interface worker
function pos(e) { const r = canvas.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; }
const mods = (e) => ({ alt: e.altKey, ctrl: e.ctrlKey, shift: e.shiftKey, meta: e.metaKey });
function ev(o) { toUi({ ev: o }); }
canvas.addEventListener('pointermove', (e) => ev({ t: 'move', ...pos(e), ...mods(e) }));
canvas.addEventListener('pointerdown', (e) => { canvas.setPointerCapture(e.pointerId); canvas.focus(); ev({ t: 'down', b: e.button, ...pos(e), ...mods(e) }); });
canvas.addEventListener('pointerup', (e) => ev({ t: 'up', b: e.button, ...pos(e), ...mods(e) }));
canvas.addEventListener('pointerleave', () => ev({ t: 'leave' }));
canvas.addEventListener('contextmenu', (e) => e.preventDefault());
// the device of a wheel event (mouse wheel or trackpad): the browser does not say, wheel-kind.js decides (?wheelsrc=unknown, local
// test route: send none, as before the interface knew it)
const wheelState = window.graineoWheelKind.state();
canvas.addEventListener('wheel', (e) => {
  e.preventDefault();
  const src = testRoute('wheelsrc') === 'unknown' ? '' : window.graineoWheelKind.classify(wheelState, { dx: e.deltaX, dy: e.deltaY, mode: e.deltaMode, wdx: e.wheelDeltaX, wdy: e.wheelDeltaY, t: e.timeStamp });
  ev({ t: 'wheel', dx: e.deltaX, dy: e.deltaY, mode: e.deltaMode, src, ...pos(e), ...mods(e) });
}, { passive: false });
const PREVENT = new Set(['o', 'e']);
function key(e, down) {
  if (pickOpen()) { if (down && e.key === 'Escape') pickCancelled('Esc'); return; } // the panel has the keys
  if ((e.metaKey || e.ctrlKey) && PREVENT.has(e.key.toLowerCase())) e.preventDefault();
  if (e.key.startsWith('Arrow')) e.preventDefault();
  ev({ t: 'key', key: e.key.length === 1 ? e.key.toUpperCase() : e.key, down, repeat: e.repeat, ...mods(e) });
}
window.addEventListener('keydown', (e) => key(e, true));
window.addEventListener('keyup', (e) => key(e, false));
window.addEventListener('focus', () => ev({ t: 'focus', down: true }));
window.addEventListener('blur', () => ev({ t: 'focus', down: false }));
new ResizeObserver(() => ev({ t: 'resize', w: canvas.clientWidth, h: canvas.clientHeight, dpr: devicePixelRatio })).observe(canvas);


// ---------------------------------------------------------------- start
(async () => {
  // probe.js checked the browser and fetched both wasm files (with progress); it never resolves when something
  // essential is missing – then its page says what, and nothing here runs
  const pkg = await window.__probe;
  demo.probe = window.__probeResult;
  const threads = Number(testRoute('threads') || navigator.hardwareConcurrency || 4);
  ioWorker = new Worker('io-worker.js');
  ioWorker.onmessage = (e) => {
    const m = e.data;
    if (m.reading) folderNote(de ? `Ordner wird gelesen … ${m.reading.entries.toLocaleString()} Dateien` : `Reading folder … ${m.reading.entries.toLocaleString()} files`);
    if (m.mounted) {
      reopenBtn.style.display = 'none';
      log(`folder ${m.mounted.folder}: ${m.mounted.files.length} photos, ${m.mounted.skipped.length} skipped${m.mounted.capped ? `, stopped after ${m.mounted.capped} entries` : ''}`);
      folderNote(m.mounted.capped ? (de ? `Mehr als ${m.mounted.capped.toLocaleString()} Dateien im Ordner und seinen Unterordnern: nur die ersten gelesen. Für alle Fotos einen Unterordner wählen.` : `More than ${m.mounted.capped.toLocaleString()} files in the folder and its subfolders: only the first were read. Choose a subfolder to see all photos.`) : null, m.mounted.capped ? 12000 : 0);
      toUi({ mounted: m.mounted });
      reportPersistence(false);
    }
    if (m.iostat) { demo.io.push(m.iostat); log(`read ${m.iostat.name}: ${(m.iostat.bytes / 1e6).toFixed(1)} MB in ${m.iostat.ms.toFixed(0)} ms (${m.iostat.reads} reads)`); }
    if (m.error) log('io: ' + m.error);
    if (m.download) saveDownload(m.download.name, m.download.bytes);
    if (m.store) storeLoaded(m.store);
    if (m.storeError) { log(`storage: ${m.storeError.what} ${m.storeError.name} ${m.storeError.msg}`); toUi({ storeEvent: { error: m.storeError } }); }
    if (m.writable) toUi({ storeEvent: { writable: m.writable.folder } });
    if (m.restored) { log(`restored ${m.restored.count} sidecars into ${m.restored.folder}`); toUi({ storeEvent: { restored: m.restored.count } }); }
    // a film file fetched on demand (io-worker.js): the interface says that a film is loading / failed (test: demo.film)
    if (m.filmFetch) { demo.film.push(m.filmFetch); log(`film ${m.filmFetch.state} ${m.filmFetch.file}${m.filmFetch.msg ? ' ' + m.filmFetch.msg : ''}`); toUi({ filmFetch: m.filmFetch }); }
    if (m.cleared) { log('storage cleared'); location.reload(); }
  };
  // what the interface kept from earlier visits (settings, export templates), before it starts
  let storeLoaded;
  const stored = new Promise((r) => { storeLoaded = r; });
  ioWorker.postMessage({ loadStore: true });
  // test hook (?corepanic=job@<n> or main@<n>, local only): the first core panics in its n-th job / n-th frame
  const testEnv = testRoute('corepanic') ? [`GRAINEO_TEST_CORE_PANIC=${testRoute('corepanic')}`] : [];
  engineArgs = [threads, pkg.engine, pkg.engineHead, pkg.engineUrl, pkg.film, []];
  const first = await startEngine(threads, pkg.engine, pkg.engineHead, pkg.engineUrl, pkg.film, testEnv);
  const eng = { cmdCtl: first.cmdCtl, cmdBuf: first.cmdBuf, cellBuf: shared.cellBuf };
  uiWorker = new Worker('ui-worker.js', { type: 'module' });
  uiWorker.onmessage = (e) => {
    const m = e.data;
    if (m.op && typeof m.op === 'object') pageOp(m.op);
    else if (m.op === 'pick') pickFolder();
    else if (m.op === 'cursor') canvas.style.cursor = { Grab: 'grab', Grabbing: 'grabbing', PointingHand: 'pointer', Text: 'text' }[m.cursor] || 'default';
    else if (m.op === 'painted') pkg.hide();
    else if (m.op === 'perf') (demo.uiPerf ||= []).push({ t: (performance.now() - T0) / 1000, frames: m.frames, ms: m.ms, worst: m.worst });
    else if (m.op === 'ready') { demo.ready = true; if (browserWeaker()) toUi({ weaker: true }); demo.uiStartMs = m.ms; demo.firstPaintMs = performance.now() - T0; log(`interface ready (${m.ms.toFixed(0)} ms in the worker)`); if (!LOCAL && (q.get('test') || q.get('folder'))) log('test routes: only from 127.0.0.1/localhost'); if (testRoute('test') === 'opfs') mountTestFolder().catch((x) => log('test folder: ' + x)); if (testRoute('folder')) mountLocalFolder(testRoute('folder')).catch((x) => log('folder: ' + x)); else if (testRoute('test') !== 'opfs') offerReopen(); }
    else if (m.op === 'fatal') {
      log(`interface stopped (${m.what}): ${m.msg}`);
      const what = m.what === 'start' ? (de ? 'Die Oberfläche konnte nicht starten.' : 'The interface could not start.') : (de ? 'Die Oberfläche ist auf einen Fehler gestoßen und wurde angehalten.' : 'The interface hit an error and stopped.');
      fatal(`<b>graineo</b><br><br>${what}`, m.msg);
    }
  };
  const store = await stored;
  demo.storeLoaded = { settings: store.settings !== null };
  const off = canvas.transferControlToOffscreen();
  uiWorker.postMessage({ init: { wasm: pkg.ui, js: pkg.uiJs, canvas: off, w: canvas.clientWidth, h: canvas.clientHeight, dpr: devicePixelRatio, cmdCtl: eng.cmdCtl, cmdBuf: eng.cmdBuf, cellBuf: eng.cellBuf, uiPanic: Number(testRoute('uipanic') || 0), perf: q.has('perf'), assets: pkg.assets, store: JSON.stringify(store) } }, [off]);
})().catch((x) => { log('start: ' + x); fatal(`<b>graineo</b><br><br>${de ? 'Start fehlgeschlagen.' : 'Start failed.'}`, String(x)); });
