// I/O worker of the demo: turns the asynchronous browser file APIs into synchronous calls for the engine.
// Every engine worker sends its WASI file calls over its own MessagePort and waits on its own shared cell; this worker
// does the call (File System Access: FileSystemFileHandle.getFile(), File.slice().arrayBuffer()), writes the bytes
// straight into the engine's shared wasm memory and wakes the caller (Atomics.notify).
// File system seen by the engine:
//   /web/<root>/<folder>/<rel>   photos of a chosen folder and its subfolders (<rel>: `a.jpg`, `Tag 1/b.raf`; <folder>:
//                       its real name, which the interface shows;
//                       directory handle from showDirectoryPicker, or File objects of an <input webkitdirectory> in
//                       browsers without it; or a local folder through the demo server, test route ?folder=) –
//                       read only
//   /data, /tmp         in memory (the engine's data folder; nothing is kept after the page is closed)
//   /downloads          in memory; every file written there is handed to the page when it is closed (export as a
//                       download) and then dropped
//   /film               the spektrafilm data (GRAINEO_FILM_DATA of the engine), read only: the file list comes from the
//                       package manifest, each file is fetched from the server the first time it is opened (one
//                       request per file, precompressed, cached by the browser) – not part of the first load
'use strict';
let mem;
const roots = new Map(); // root id -> { folder, key, files: Map(rel path -> { handle?, file? }), dirs: Set(rel path) }
let nextRoot = 1;
const memFiles = new Map(); // path -> Uint8Array
const memDirs = new Set(['/', '/data', '/tmp', '/web', '/downloads']);
const fds = new Map(); // fd -> { path, type, entry?, file?, pos, write, stats }
let nextFd = 10;
const ENOENT = 44, EBADF = 8, EISDIR = 31, EACCES = 2, EEXIST = 20, ENOSYS = 52, EIO = 29;
const T_DIR = 3, T_FILE = 4;
const EXT = /\.(x3f|raf|dng|cr2|cr3|arw|nef|nrw|orf|rw2|pef|srw|jpg|jpeg)$/i;
// files left out and counted as "not supported" (the interface says how many): finished images and videos the browser
// version does not open, and RAW formats it cannot read (measured 17.12.2026 on raw.pixls.us samples: Leica/Panasonic
// RAW, Minolta MRW, Epson ERF, Hasselblad 3FR, Kodak DCR/KDC and others without a reader in the computing core)
const SKIP = /\.(heic|heif|tif|tiff|png|webp|avif|gif|bmp|mov|mp4|m4v|avi|mts|crw|kdc|dcr|erf|mrw|3fr|fff|iiq|mos|mef|raw|rwl|srf|sr2|x3i|gpr)$/i;

function norm(p) {
  const out = [];
  for (const x of p.split('/')) { if (x === '' || x === '.') continue; if (x === '..') out.pop(); else out.push(x); }
  return '/' + out.join('/');
}
function resolve(dirfd, p) {
  if (p.startsWith('/')) return norm(p);
  const base = dirfd === 3 ? '/' : (fds.get(dirfd) || {}).path;
  if (base === undefined) return null;
  return norm(base + '/' + p);
}
// film data served by the page (manifest.film): { base url, files: Map(rel -> { size, file }), dirs: Set(rel) }
let film = null;
function setFilm(m) {
  const files = new Map(), dirs = new Set(['']);
  for (const [rel, size] of m.files) {
    files.set(rel, { size });
    for (let i = rel.indexOf('/'); i > 0; i = rel.indexOf('/', i + 1)) dirs.add(rel.slice(0, i));
  }
  film = { base: m.base, files, dirs, fail: m.fail || '' };
}
// a film file as far as this worker uses a File: fetched whole on the first read (the server sends it compressed;
// a range request would bypass that), then sliced in memory. A failed request is tried again twice (after 1 and 3 s);
// the page hears of every fetch (`filmFetch`: start, done, failed) so the interface can say that a film is loading and
// offer to try again ([`retryFilm`]). Later reads of the same file come from memory, later visits from the HTTP cache
// (hashed names, immutable).
const filmFailed = new Set();
const sleepMs = (ms) => new Promise((r) => setTimeout(r, ms));
async function fetchFilm(rel) {
  const url = film.base + rel.split('/').map(encodeURIComponent).join('/');
  let last = null;
  for (const wait of [0, 1000, 3000]) {
    if (wait) await sleepMs(wait);
    if (film.fail && rel.startsWith(film.fail)) { last = 'test: ?filmfail'; continue; }
    try {
      const r = await fetch(url);
      if (r.ok) return await r.blob();
      last = `HTTP ${r.status}`;
    } catch (x) { last = String(x); }
  }
  throw new Error(last);
}
function filmFile(rel, size) {
  let blob = null;
  // after a failure the file stays failed (no new request for every tile) until the interface asks to try again
  const whole = () => (filmFailed.has(rel) ? Promise.reject(EIO) : blob ||= (() => {
    postMessage({ filmFetch: { state: 'start', file: rel, size } });
    return fetchFilm(rel).then((b) => {
      filmFailed.delete(rel);
      postMessage({ filmFetch: { state: 'done', file: rel, size } });
      return b;
    }, (x) => {
      blob = null;
      filmFailed.add(rel);
      postMessage({ filmFetch: { state: 'failed', file: rel, size, msg: String(x && x.message || x) } });
      throw EIO;
    });
  })());
  return { size, slice: (a, b) => ({ arrayBuffer: async () => (await whole()).slice(a, b).arrayBuffer() }), whole };
}
// "Erneut versuchen" of the interface: fetch the files that failed again (the next render then reads them from memory)
function retryFilm() {
  film.fail = '';
  for (const rel of [...filmFailed]) {
    const f = film && film.files.get(rel);
    if (!f) continue;
    filmFailed.delete(rel);
    f.file ||= filmFile(rel, f.size);
    f.file.whole().catch(() => {});
  }
}
function lookupFilm(path) {
  if (!film || !(path === '/film' || path.startsWith('/film/'))) return undefined;
  const rel = path.slice(6);
  if (film.dirs.has(rel)) return { type: T_DIR, size: 0 };
  const f = film.files.get(rel);
  if (!f) return null;
  f.file ||= filmFile(rel, f.size);
  return { type: T_FILE, size: f.size, entry: { file: f.file } };
}

// what is at a path: { type, size, entry } or null
async function lookup(path) {
  if (memDirs.has(path)) return { type: T_DIR, size: 0 };
  if (memFiles.has(path)) return { type: T_FILE, size: memFiles.get(path).length, mem: true };
  const fl = lookupFilm(path);
  if (fl !== undefined) return fl;
  const m = /^\/web\/(\d+)(?:\/([^/]+)(?:\/(.*))?)?$/.exec(path);
  if (m) {
    const root = roots.get(Number(m[1]));
    if (!root || (m[2] && m[2] !== root.folder)) return null;
    if (!m[3] || root.dirs.has(m[3])) return { type: T_DIR, size: 0 };
    const entry = root.files.get(m[3]);
    if (!entry) return null;
    if (!entry.file) entry.file = await entry.handle.getFile();
    return { type: T_FILE, size: entry.file.size, entry };
  }
  return null;
}
// a finished file in the download folder (closed after writing, or renamed into it): to the page, which offers it as
// a download; nothing stays here. A file still open elsewhere waits for its last close.
// Hidden names (".export-0-NAME.jpg") are the exporter's temporary files: they are offered only under the name they
// are renamed to, so the download carries the real file name.
function offerDownload(path) {
  if (!path.startsWith('/downloads/') || !memFiles.has(path)) return;
  if (path.slice(path.lastIndexOf('/') + 1).startsWith('.')) return;
  for (const f of fds.values()) if (f.path === path) return;
  const bytes = memFiles.get(path);
  memFiles.delete(path);
  postMessage({ download: { name: path.slice('/downloads/'.length), bytes } }, [bytes.buffer]);
}
const parentOf = (p) => p.slice(0, p.lastIndexOf('/')) || '/';
// entries of a folder: [name, type] sorted by name (memory folders and files, chosen folders, the film data tree)
function children(dir) {
  const out = new Map();
  const pre = dir === '/' ? '/' : dir + '/';
  const add = (rest, type) => { const i = rest.indexOf('/'); if (i < 0) out.set(rest, type); else out.set(rest.slice(0, i), T_DIR); };
  for (const d of memDirs) if (d.startsWith(pre) && d.length > pre.length) add(d.slice(pre.length), T_DIR);
  for (const f of memFiles.keys()) if (f.startsWith(pre)) add(f.slice(pre.length), T_FILE);
  const m = /^\/web\/(\d+)\/([^/]+)(?:\/(.+))?$/.exec(dir);
  const root = m && roots.get(Number(m[1]));
  if (root && root.folder === m[2] && (!m[3] || root.dirs.has(m[3]))) {
    const rel = m[3] ? m[3] + '/' : '';
    for (const d of root.dirs) if (d.startsWith(rel) && d.length > rel.length) add(d.slice(rel.length), T_DIR);
    for (const f of root.files.keys()) if (f.startsWith(rel)) add(f.slice(rel.length), T_FILE);
  }
  if (dir === '/web') for (const id of roots.keys()) out.set(String(id), T_DIR);
  if (/^\/web\/\d+$/.test(dir) && roots.get(Number(dir.slice(5)))) out.set(roots.get(Number(dir.slice(5))).folder, T_DIR);
  // the film data tree of the package (when the page serves one, `film` of the film section)
  if (typeof film !== 'undefined' && film && (dir === '/film' || dir.startsWith('/film/'))) {
    const rel = dir === '/film' ? '' : dir.slice(6) + '/';
    for (const d of film.dirs) if (d && d.startsWith(rel) && d.length > rel.length) add(d.slice(rel.length), T_DIR);
    for (const f of film.files.keys()) if (f.startsWith(rel)) add(f.slice(rel.length), T_FILE);
  }
  return [...out.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1));
}
const writable = (p) => p.startsWith('/data/') || p.startsWith('/tmp/') || p.startsWith('/downloads/');

async function op(r, mem) {
  switch (r.op) {
    case 'stat': {
      const path = resolve(r.dirfd, r.path); if (path === null) throw EBADF;
      const s = await lookup(path); if (!s) throw ENOENT;
      return { value: s.size, type: s.type };
    }
    case 'open': {
      const path = resolve(r.dirfd, r.path); if (path === null) throw EBADF;
      let s = await lookup(path);
      const creat = r.oflags & 1, dir = r.oflags & 2, excl = r.oflags & 4, trunc = r.oflags & 8;
      if (s && excl && creat) throw EEXIST;
      if (!s) {
        if (!creat) throw ENOENT;
        if (!writable(path) || !memDirs.has(parentOf(path))) throw EACCES;
        memFiles.set(path, new Uint8Array(0));
        s = { type: T_FILE, size: 0, mem: true };
      }
      if (dir && s.type !== T_DIR) throw 54; // ENOTDIR
      if ((r.write || trunc) && !s.mem && s.type === T_FILE) throw EACCES; // photos are read only
      if (trunc && s.mem) memFiles.set(path, new Uint8Array(0));
      const fd = nextFd++;
      fds.set(fd, { path, type: s.type, entry: s.entry, mem: !!s.mem, write: !!(r.write || trunc || creat), pos: 0, bytes: 0, ms: 0, reads: 0 });
      return { value: fd };
    }
    case 'read': {
      const f = fds.get(r.fd); if (!f) throw EBADF; if (f.type === T_DIR) throw EISDIR;
      const pos = r.at !== undefined ? r.at : f.pos;
      let bytes;
      const t = performance.now();
      if (f.mem) {
        const d = memFiles.get(f.path) || new Uint8Array(0);
        bytes = d.subarray(pos, Math.min(d.length, pos + r.len));
      } else {
        const file = f.entry.file;
        const end = Math.min(file.size, pos + r.len);
        bytes = end > pos ? new Uint8Array(await file.slice(pos, end).arrayBuffer()) : new Uint8Array(0);
        // never more than asked for: the caller's buffer ends there
        if (bytes.length > end - pos) { console.error(`io: read of ${end - pos} bytes got ${bytes.length}`); bytes = bytes.subarray(0, Math.max(0, end - pos)); }
        f.bytes += bytes.length; f.reads++; f.ms += performance.now() - t;
      }
      new Uint8Array(mem.buffer, r.ptr, bytes.length).set(bytes);
      if (r.at === undefined) f.pos = pos + bytes.length;
      return { value: bytes.length };
    }
    case 'write': {
      const f = fds.get(r.fd); if (!f) throw EBADF; if (!f.mem) throw EACCES;
      const d = memFiles.get(f.path) || new Uint8Array(0);
      const end = f.pos + r.len;
      const nd = end > d.length ? new Uint8Array(end) : d;
      if (nd !== d) nd.set(d);
      nd.set(new Uint8Array(mem.buffer, r.ptr, r.len), f.pos);
      memFiles.set(f.path, nd); f.pos = end;
      return { value: r.len };
    }
    case 'seek': {
      const f = fds.get(r.fd); if (!f) throw EBADF;
      const size = f.mem ? (memFiles.get(f.path) || []).length : f.entry ? f.entry.file.size : 0;
      const np = r.whence === 0 ? r.off : r.whence === 1 ? f.pos + r.off : size + r.off;
      if (np < 0) throw 28;
      f.pos = np;
      return { value: np };
    }
    case 'fstat': {
      const f = fds.get(r.fd); if (!f) throw EBADF;
      const size = f.type === T_DIR ? 0 : f.mem ? (memFiles.get(f.path) || []).length : f.entry.file.size;
      return { value: size, type: f.type };
    }
    case 'truncate': {
      const f = fds.get(r.fd); if (!f || !f.mem) throw EACCES;
      const d = memFiles.get(f.path) || new Uint8Array(0);
      const nd = new Uint8Array(r.size); nd.set(d.subarray(0, Math.min(d.length, r.size)));
      memFiles.set(f.path, nd);
      return { value: 0 };
    }
    case 'close': {
      const f = fds.get(r.fd); if (!f) throw EBADF;
      fds.delete(r.fd);
      // a finished file in the download folder: to the page (it offers it as a download), then gone here
      if (f.mem && f.write) offerDownload(f.path);
      // read statistics of a photo (shown in the demo's measurements)
      if (!f.mem && f.bytes > 1e6) postMessage({ iostat: { name: f.path.split('/').pop(), bytes: f.bytes, ms: f.ms, reads: f.reads } });
      return { value: 0 };
    }
    case 'mkdir': {
      const path = resolve(r.dirfd, r.path); if (path === null) throw EBADF;
      if (!writable(path + '/')) throw EACCES;
      if (memDirs.has(path)) throw EEXIST;
      // as a file system: the parent must exist (create_dir_all creates the ancestors itself on ENOENT)
      if (!memDirs.has(parentOf(path))) throw ENOENT;
      memDirs.add(path);
      return { value: 0 };
    }
    case 'unlink': {
      const path = resolve(r.dirfd, r.path);
      if (!memFiles.delete(path)) throw ENOENT;
      return { value: 0 };
    }
    case 'rmdir': {
      const path = resolve(r.dirfd, r.path);
      if (!memDirs.delete(path)) throw ENOENT;
      return { value: 0 };
    }
    case 'readdir': {
      // WASI fd_readdir: dirents (d_next u64, d_ino u64, d_namlen u32, d_type u8, 3 bytes padding, name) from entry
      // number `cookie` on, written straight into the caller's buffer; value = bytes used (less than len = the end)
      const f = fds.get(r.fd); if (!f) throw EBADF; if (f.type !== T_DIR) throw 54;
      const names = children(f.path);
      const enc = new TextEncoder();
      const out = new Uint8Array(mem.buffer, r.ptr, r.len);
      let at = 0;
      for (let i = Number(r.cookie); i < names.length && at < r.len; i++) {
        const [name, type] = names[i];
        const b = enc.encode(name);
        const head = new Uint8Array(24);
        const hv = new DataView(head.buffer);
        hv.setBigUint64(0, BigInt(i + 1), true);
        hv.setBigUint64(8, BigInt(i + 1), true);
        hv.setUint32(16, b.length, true);
        hv.setUint8(20, type);
        // a dirent cut at the end of the buffer is fine: the caller asks again from its cookie with a larger buffer
        const whole = new Uint8Array(24 + b.length); whole.set(head); whole.set(b, 24);
        const n = Math.min(whole.length, r.len - at);
        out.set(whole.subarray(0, n), at);
        at += n;
      }
      return { value: at };
    }
    case 'rename': {
      const a = resolve(r.dirfd, r.path), b = resolve(r.dirfd2, r.path2);
      if (memDirs.has(a) && writable(a + '/') && writable(b + '/') && !memDirs.has(b) && !memFiles.has(b)) {
        // a whole folder in memory: every folder and file below it moves along
        const move = (p) => b + p.slice(a.length);
        for (const d of [...memDirs]) if (d === a || d.startsWith(a + '/')) { memDirs.delete(d); memDirs.add(move(d)); }
        for (const f of [...memFiles.keys()]) if (f.startsWith(a + '/')) { memFiles.set(move(f), memFiles.get(f)); memFiles.delete(f); }
        return { value: 0 };
      }
      if (!memFiles.has(a) || !writable(b)) throw ENOSYS;
      memFiles.set(b, memFiles.get(a)); memFiles.delete(a);
      offerDownload(b);
      return { value: 0 };
    }
  }
  throw ENOSYS;
}

// ---------------------------------------------------------------- the browser's storage (OPFS) for the interface
// What the interface keeps between visits (it has no file system of its own; sysdirs::vfs holds the files in memory and
// hands every change here through the page):
//   graineo/settings.json               the app's settings (library::settings::MemoryStore)
//   graineo/data/<folder>/<name>.json   files of the interface's data folder kept between visits (export templates)
//   graineo/sidecars/<key>/<NAME.xmp>   the XMP sidecars of photos of chosen folders – the copy in the browser, read
//                                       back when the same folder is chosen again. <key> is the folder's name; a second
//                                       folder of the same name (another place on disk) gets "<name>~2" … ([folderKey]).
//   IndexedDB graineo-folders/keys      <key> → the folder's handle, to tell folders of the same name apart
// With "XMP neben die Fotos schreiben" (a folder chosen with write access, Chrome/Edge) the sidecar is also written into
// the chosen folder itself – only names ending in .xmp, never a photo. Writes run one after the other; a failure
// (storage full, write access gone) goes to the page as `storeError` and never stops the app.
const STORE = 'graineo';
let storeChain = Promise.resolve();
let inFolder = false; // the app's switch "XMP neben die Fotos schreiben" (only then a writable folder is written to)
const isXmp = (name) => /\.xmp$/i.test(name) && !name.includes('/') && !name.startsWith('.');
// The storage key of a chosen folder (see above): the key of the same folder chosen before (`isSameEntry` on the kept
// handles), else its name when no other folder of that name has it, else "<name>~2", "~3" … Without a handle (file
// input, test route) the name, as before.
const FOLDERS = { db: 'graineo-folders', store: 'keys' };
function foldersDb(mode, f) {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(FOLDERS.db, 1);
    open.onupgradeneeded = () => open.result.createObjectStore(FOLDERS.store);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction(FOLDERS.store, mode);
      const out = f(tx.objectStore(FOLDERS.store));
      tx.oncomplete = () => { open.result.close(); resolve(out && 'result' in out ? out.result : undefined); };
      tx.onerror = () => { open.result.close(); reject(tx.error); };
    };
  });
}
async function folderKey(name, handle) {
  if (!handle) return name;
  try {
    const keys = (await foldersDb('readonly', (st) => st.getAllKeys())) || [];
    const handles = (await foldersDb('readonly', (st) => st.getAll())) || [];
    for (let i = 0; i < keys.length; i++) if (await handles[i].isSameEntry(handle).catch(() => false)) return keys[i];
    const taken = new Set(keys);
    let key = name;
    for (let n = 2; taken.has(key); n++) key = `${name}~${n}`;
    await foldersDb('readwrite', (st) => st.put(handle, key));
    return key;
  } catch (_) {
    return name; // no IndexedDB (private window): by name, as before
  }
}
async function storeDir(parts, create) {
  let d = await navigator.storage.getDirectory();
  for (const p of [STORE, ...parts]) d = await d.getDirectoryHandle(p, { create });
  return d;
}
async function readText(dir, name) {
  try { return await (await (await dir.getFileHandle(name)).getFile()).text(); } catch (_) { return null; }
}
async function writeText(dir, name, text) {
  const fh = await dir.getFileHandle(name, { create: true });
  if (!fh.createWritable) {
    // browsers without writable streams (Safari before 26): the synchronous access handle, which this dedicated
    // worker may use in the origin-private file system (not in a chosen folder: those browsers never have one)
    const h = await fh.createSyncAccessHandle();
    try { const b = new TextEncoder().encode(text); h.truncate(0); h.write(b, { at: 0 }); h.flush(); } finally { h.close(); }
    return;
  }
  const w = await fh.createWritable();
  await w.write(text);
  await w.close();
}
// what the interface kept from earlier visits – sent to it before it starts: the settings (or null) and the files of
// its data folder it keeps (`data`: [relative path, text], export templates)
async function loadStore() {
  let settings = null;
  const data = [];
  try { settings = await readText(await storeDir([], false), 'settings.json'); } catch (_) { /* none yet */ }
  try {
    for await (const [folder, d] of (await storeDir(['data'], false)).entries()) {
      if (d.kind !== 'directory') continue;
      for await (const [name, h] of d.entries()) if (h.kind === 'file' && dataName(name)) data.push([`${folder}/${name}`, await (await h.getFile()).text()]);
    }
  } catch (_) { /* none yet */ }
  return { settings, data };
}
// a kept file of the data folder: `<folder>/<name>.json`, one level (browser.rs `KEPT_DATA`)
const dataName = (name) => /\.json$/i.test(name) && !name.startsWith('.') && !name.includes('/');
// the sidecars of a folder (relative paths, also in subfolders): those in the folder itself and the browser's copies,
// the newer of two with the same path
async function sidecarsOf(key, beside) {
  const best = new Map(); // rel path -> { text, t }
  for (const [rel, file] of beside) best.set(rel, { text: await file.text(), t: file.lastModified });
  const walk = async (dir, prefix) => {
    for await (const [name, h] of dir.entries()) {
      if (h.kind === 'directory') { await walk(h, prefix + name + '/'); continue; }
      if (!isXmp(name)) continue;
      const f = await h.getFile();
      const have = best.get(prefix + name);
      if (!have || f.lastModified > have.t) best.set(prefix + name, { text: await f.text(), t: f.lastModified });
    }
  };
  try { await walk(await storeDir(['sidecars', key], false), ''); } catch (_) { /* no copies of this folder yet */ }
  return [...best.entries()].map(([rel, v]) => [rel, v.text]);
}
// the folder `rel` (`a/b`, '' = the folder itself) below the directory handle `dir`
async function subDir(dir, rel, create) {
  for (const p of rel.split('/').filter(Boolean)) dir = await dir.getDirectoryHandle(p, { create });
  return dir;
}
const splitRel = (rel) => { const i = rel.lastIndexOf('/'); return i < 0 ? ['', rel] : [rel.slice(0, i), rel.slice(i + 1)]; };
const storeFail = (what, x) => postMessage({ storeError: { what, name: (x && x.name) || 'Error', msg: (x && x.message) || String(x) } });
// one change from the interface: { settings: text } or { path: '/web/<id>/<folder>/<NAME.xmp>', text | remove }
function persist(c) {
  storeChain = storeChain.then(async () => {
    if (c.settings !== undefined) {
      try { await writeText(await storeDir([], true), 'settings.json', c.settings); } catch (x) { storeFail('settings', x); }
      return;
    }
    if (c.data !== undefined) {
      const [folder, name, more] = String(c.data).split('/');
      if (!folder || folder.startsWith('.') || !dataName(name || '') || more !== undefined) return;
      try {
        if (c.remove) await (await storeDir(['data', folder], false)).removeEntry(name).catch(() => {});
        else await writeText(await storeDir(['data', folder], true), name, c.text);
      } catch (x) { storeFail('data', x); }
      return;
    }
    // /web/<id>/<folder>/<rel>: the sidecar of a photo in the folder or one of its subfolders (only where the folder
    // was read: a subfolder is never made up)
    const m = /^\/web\/(\d+)\/([^/]+)\/(.+)$/.exec(c.path || '');
    if (!m || m[3].split('/').some((p) => p === '' || p === '.' || p === '..')) return;
    const root = roots.get(Number(m[1]));
    const [sub, name] = splitRel(m[3]);
    if (!isXmp(name) || (root && sub && !root.dirs.has(sub))) return;
    const key = root ? root.key : m[2];
    const store = async (create) => subDir(await storeDir(['sidecars', key], create), sub, create);
    if (c.remove) {
      // a sidecar graineo made a moment ago and took back (⌘Z)
      try { await (await store(false)).removeEntry(name); } catch (_) { /* not kept */ }
      if (inFolder && root && root.writable && root.handle) await subDir(root.handle, sub, false).then((d) => d.removeEntry(name)).catch(() => {});
      return;
    }
    try { await writeText(await store(true), name, c.text); } catch (x) { storeFail('sidecar', x); }
    if (inFolder && root && root.writable && root.handle) {
      try { await writeText(await subDir(root.handle, sub, false), name, c.text); } catch (x) { root.writable = false; storeFail('folder', x); }
    }
  });
}
// write access to a chosen folder was granted (the page asked): the browser's copies of its sidecars go into it
async function grantWrite(handle) {
  for (const root of roots.values()) {
    if (!root.handle || !(await root.handle.isSameEntry(handle))) continue;
    root.writable = true;
    try {
      const copy = async (dir, rel) => {
        for await (const [name, h] of dir.entries()) {
          if (h.kind === 'directory') { if (root.dirs.has(rel + name)) await copy(h, rel + name + '/'); continue; }
          if (isXmp(name)) await writeText(await subDir(root.handle, rel, false), name, await (await h.getFile()).text());
        }
      };
      await copy(await storeDir(['sidecars', root.key], false), '');
    } catch (x) { if (x && x.name !== 'NotFoundError') storeFail('folder', x); }
    postMessage({ writable: { folder: root.folder } });
  }
}
// "Im Browser gespeicherte Daten löschen": settings and every sidecar copy (never anything in a chosen folder)
async function clearStore() {
  await storeChain;
  try { await (await navigator.storage.getDirectory()).removeEntry(STORE, { recursive: true }); } catch (x) { if (x.name !== 'NotFoundError') return storeFail('clear', x); }
  try { await foldersDb('readwrite', (st) => st.clear()); } catch (_) { /* nothing kept */ }
  postMessage({ cleared: true });
}
// the browser's copies of a folder's sidecars as one ZIP (stored, no compression) – for browsers that cannot write
// into the folder
const CRC = (() => { const t = new Uint32Array(256); for (let n = 0; n < 256; n++) { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; t[n] = c >>> 0; } return t; })();
function crc32(b) { let c = 0xffffffff; for (let i = 0; i < b.length; i++) c = CRC[(c ^ b[i]) & 0xff] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; }
function zip(files) {
  const enc = new TextEncoder(), parts = [], central = [];
  let off = 0;
  for (const [name, data] of files) {
    const n = enc.encode(name), crc = crc32(data);
    const h = new DataView(new ArrayBuffer(30));
    h.setUint32(0, 0x04034b50, true); h.setUint16(4, 20, true); h.setUint16(6, 0x0800, true);
    h.setUint32(14, crc, true); h.setUint32(18, data.length, true); h.setUint32(22, data.length, true); h.setUint16(26, n.length, true);
    parts.push(new Uint8Array(h.buffer), n, data);
    const c = new DataView(new ArrayBuffer(46));
    c.setUint32(0, 0x02014b50, true); c.setUint16(4, 20, true); c.setUint16(6, 20, true); c.setUint16(8, 0x0800, true);
    c.setUint32(16, crc, true); c.setUint32(20, data.length, true); c.setUint32(24, data.length, true); c.setUint16(28, n.length, true); c.setUint32(42, off, true);
    central.push(new Uint8Array(c.buffer), n);
    off += 30 + n.length + data.length;
  }
  const size = central.reduce((a, b) => a + b.length, 0);
  const e = new DataView(new ArrayBuffer(22));
  e.setUint32(0, 0x06054b50, true); e.setUint16(8, files.length, true); e.setUint16(10, files.length, true); e.setUint32(12, size, true); e.setUint32(16, off, true);
  const all = [...parts, ...central, new Uint8Array(e.buffer)];
  const out = new Uint8Array(all.reduce((a, b) => a + b.length, 0));
  let at = 0; for (const b of all) { out.set(b, at); at += b.length; }
  return out;
}
async function zipSidecars(folder) {
  await storeChain;
  const files = [];
  // the folder as the interface names it: the storage key of the last mounted folder of that name
  const root = [...roots.values()].reverse().find((r) => r.folder === folder);
  const walk = async (dir, rel) => {
    for await (const [name, h] of dir.entries()) {
      if (h.kind === 'directory') await walk(h, rel + name + '/');
      else if (isXmp(name)) files.push([rel + name, new Uint8Array(await (await h.getFile()).arrayBuffer())]);
    }
  };
  try { await walk(await storeDir(['sidecars', root ? root.key : folder], false), ''); } catch (_) { /* none */ }
  files.sort((a, b) => (a[0] < b[0] ? -1 : 1));
  const bytes = zip(files);
  postMessage({ download: { name: `${folder}-xmp.zip`, bytes } }, [bytes.buffer]);
}

// "Sicherung wiederherstellen …": a backup (the ZIP of [zipSidecars], or single .xmp files) chosen on the page goes
// into the browser's copies of the folder's sidecars; the folder is then read again, so the interface loads them like
// sidecars kept from an earlier visit. Only names ending in .xmp, relative paths without '..'; entries stored or
// deflated (a ZIP repacked by another program).
async function unzip(bytes) {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let end = -1;
  for (let i = bytes.length - 22; i >= Math.max(0, bytes.length - 65557); i--) if (v.getUint32(i, true) === 0x06054b50) { end = i; break; }
  if (end < 0) throw new Error('not a ZIP file');
  const n = v.getUint16(end + 10, true);
  let at = v.getUint32(end + 16, true);
  const out = [];
  const dec = new TextDecoder();
  for (let k = 0; k < n; k++) {
    if (v.getUint32(at, true) !== 0x02014b50) throw new Error('damaged ZIP file');
    const method = v.getUint16(at + 10, true), size = v.getUint32(at + 20, true);
    const nameLen = v.getUint16(at + 28, true), extra = v.getUint16(at + 30, true), comment = v.getUint16(at + 32, true);
    const local = v.getUint32(at + 42, true);
    const name = dec.decode(bytes.subarray(at + 46, at + 46 + nameLen));
    at += 46 + nameLen + extra + comment;
    const start = local + 30 + v.getUint16(local + 26, true) + v.getUint16(local + 28, true);
    const raw = bytes.subarray(start, start + size);
    let data;
    if (method === 0) data = raw;
    else if (method === 8) data = new Uint8Array(await new Response(new Blob([raw]).stream().pipeThrough(new DecompressionStream('deflate-raw'))).arrayBuffer());
    else continue;
    out.push([name, dec.decode(data)]);
  }
  return out;
}
async function restoreBackup(r) {
  await storeChain;
  const root = [...roots.values()].reverse().find((x) => x.folder === r.folder);
  if (!root) throw new Error('folder not open');
  const entries = [];
  for (const f of r.files) {
    if (/\.zip$/i.test(f.name)) entries.push(...await unzip(new Uint8Array(await f.arrayBuffer())));
    else if (isXmp(f.name)) entries.push([f.name, await f.text()]);
  }
  let n = 0;
  for (const [rel, text] of entries) {
    const [sub, name] = splitRel(rel);
    if (!isXmp(name) || sub.split('/').some((p) => p === '.' || p === '..' || p.startsWith('.'))) continue;
    await writeText(await subDir(await storeDir(['sidecars', root.key], true), sub, true), name, text);
    n++;
  }
  postMessage({ restored: { folder: r.folder, count: n } });
  // read the folder again: its sidecars now include the restored ones (the newer of folder and browser copy)
  if (n) await mount(root.source);
}

// The core a port belongs to: a restarted core (main.js, engineStopped) gets a new memory, new ports and an empty
// file table; the ports of the old one are closed, an answer still under way for it never touches the new memory.
let coreGen = 0;
let corePorts = [];
function newCore(gen, memory) {
  if (gen === coreGen) return;
  coreGen = gen;
  for (const p of corePorts) p.close();
  corePorts = [];
  fds.clear();
  mem = memory;
}
function serve(port, ctl) {
  const memory = mem; // this core's memory (sent before its ports)
  corePorts.push(port);
  port.onmessage = async (e) => {
    let res = { value: 0, type: 0 }, err = 0;
    try { res = await op(e.data, memory); } catch (x) { err = typeof x === 'number' ? x : EIO; if (typeof x !== 'number') console.error('io', e.data.op, x); }
    ctl[1] = err;
    ctl[2] = (res.value || 0) % 4294967296;
    ctl[3] = Math.floor((res.value || 0) / 4294967296);
    ctl[4] = res.type || 0;
    ctl[5] = e.data.seq | 0;
    Atomics.store(ctl, 0, 1);
    Atomics.notify(ctl, 0);
  };
}

// A file of the server's test route as far as this worker uses a File: size and slice(a, b).arrayBuffer()
function remoteFile(f) {
  return {
    size: f.size,
    slice: (a, b) => ({
      arrayBuffer: async () => {
        const r = await fetch(f.url, { headers: { Range: `bytes=${a}-${b - 1}` } });
        if (r.status !== 206 && r.status !== 200) throw EIO;
        const buf = await r.arrayBuffer();
        // a server answering without the range sends the whole file
        return r.status === 200 ? buf.slice(a, b) : buf;
      },
    }),
  };
}

// Reading a chosen folder stops after this many entries (a whole disk chosen by mistake must not block the page) and
// below this depth; hidden folders, packages and system folders are never looked into (as the desktop's "Ordner
// ansehen", `view_folder::skipped`).
const MAX_ENTRIES = 20000;
const MAX_DEPTH = 12;
const skippedDir = (name) => {
  const lower = name.toLowerCase();
  return name.startsWith('.') || ['.photoslibrary', '.lrdata', '.app', '.graineopreviews', '.bundle'].some((e) => lower.endsWith(e))
    || ['$recycle.bin', 'recycler', 'recycled', 'system volume information'].includes(lower);
};

// a chosen folder: its photos, also in subfolders, become /web/<id>/<folder>/<rel>; the interface lists the subfolders
// like a folder viewed on the desktop (subfolders included by default, switch in the folder's menu)
async function mount(m) {
  const id = nextRoot++;
  const map = new Map();
  const dirs = new Set();
  const files = [], skipped = [], xmp = [];
  let entries = 0, capped = false;
  const progress = () => { if (++entries % 500 === 0) postMessage({ reading: { folder: m.name, entries } }); return entries <= MAX_ENTRIES || !(capped = true); };
  const add = (rel, entry, size) => {
    const name = rel.slice(rel.lastIndexOf('/') + 1);
    if (EXT.test(name)) { map.set(rel, entry); files.push({ name: rel, size }); }
    else if (SKIP.test(name)) skipped.push(rel);
  };
  // the parent folders of `rel` are known folders (only those that hold something graineo reads)
  const known = (rel) => { for (let i = rel.indexOf('/'); i >= 0; i = rel.indexOf('/', i + 1)) dirs.add(rel.slice(0, i)); };
  if (m.handle) {
    // breadth first: the folder's own photos come first when the limit is hit
    const queue = [[m.handle, '', 0]];
    while (queue.length && !capped) {
      const [dir, prefix, depth] = queue.shift();
      for await (const [name, h] of dir.entries()) {
        if (!progress()) break;
        if (h.kind === 'directory') {
          if (!skippedDir(name) && depth < MAX_DEPTH) queue.push([h, prefix + name + '/', depth + 1]);
          continue;
        }
        if (name.startsWith('.')) continue;
        const rel = prefix + name;
        if (isXmp(name)) { xmp.push([rel, await h.getFile()]); known(rel); continue; }
        if (!EXT.test(name)) { if (SKIP.test(name)) skipped.push(rel); continue; }
        const file = await h.getFile();
        add(rel, { handle: h, file }, file.size);
        known(rel);
      }
    }
  } else if (m.remote) {
    // test route ?folder=<path>: the files of a local folder through the demo server (read only, byte ranges)
    for (const f of m.remote) { add(f.name, { file: remoteFile(f) }, f.size); known(f.name); }
  } else {
    // webkitdirectory: File objects with paths relative to the parent of the chosen folder ("Ordner/Tag 1/a.jpg");
    // dropped folders and photos (main.js): their paths relative to the folder in `rels`
    for (const [i, file] of m.files.entries()) {
      if (!progress()) break;
      const parts = m.rels ? m.rels[i].split('/') : (file.webkitRelativePath || file.name).split('/').slice(1);
      if (!parts.length) parts.push(file.name);
      if (parts.length - 1 > MAX_DEPTH || parts.slice(0, -1).some(skippedDir) || file.name.startsWith('.')) continue;
      const rel = parts.join('/');
      known(rel);
      if (isXmp(file.name)) { xmp.push([rel, file]); continue; }
      add(rel, { file }, file.size);
    }
  }
  // stable order: folder by folder, names within (the interface sorts as it likes; the engine's listing follows this)
  files.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  // the folder keeps its real name in the path: the interface shows the last part of it
  const folder = (m.name || '').replace(/[/\\\0]/g, '_').replace(/^\.+$/, '') || 'folder';
  // write access (chosen with "XMP neben die Fotos schreiben"): sidecars also go into the folder itself
  const writable = !!m.handle && (await m.handle.queryPermission({ mode: 'readwrite' }).catch(() => 'denied')) === 'granted';
  const key = await folderKey(folder, m.handle);
  roots.set(id, { folder, key, files: map, dirs, handle: m.handle || null, writable, source: m });
  const sidecars = await sidecarsOf(key, xmp);
  postMessage({ mounted: { root: `/web/${id}/${folder}`, folder: m.name, files: files.map((f) => f.name), skipped, sidecars, writable, canWrite: !!m.handle, capped: capped ? MAX_ENTRIES : 0 } });
}

onmessage = (e) => {
  const m = e.data;
  if (m.mem) newCore(m.core || 1, m.mem);
  if (m.port) serve(m.port, m.ctl);
  if (m.film) setFilm(m.film);
  if (m.filmRetry) retryFilm();
  if (m.mount) mount(m.mount).catch((x) => postMessage({ error: 'Ordner lesen: ' + x }));
  if (m.loadStore) loadStore().then((store) => postMessage({ store }));
  if (m.persist) persist(m.persist);
  if (m.inFolder !== undefined) inFolder = !!m.inFolder;
  if (m.grant) grantWrite(m.grant).catch((x) => storeFail('folder', x));
  if (m.clearStore) clearStore();
  if (m.zipSidecars) zipSidecars(m.zipSidecars).catch((x) => storeFail('zip', x));
  if (m.restore) restoreBackup(m.restore).catch((x) => storeFail('restore', x));
};
