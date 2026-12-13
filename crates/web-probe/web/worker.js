// One wasm thread of the probe: a minimal WASI preview1 layer (read-only files preloaded into shared buffers,
// stdout/stderr to the page) plus wasi-threads (thread-spawn goes to the page, which hands it to an idle worker).
'use strict';
let mem, module, files, args, env, tidCounter, sleepCell, isMain;
const fds = new Map(); // fd -> {kind:'file'|'dir', data:Uint8Array, pos, path}
let nextFd = 4;
let outBuf = { 1: '', 2: '' };

class Exit { constructor(code) { this.code = code; } }

const enc = new TextEncoder();
const dec = new TextDecoder();
const u8 = () => new Uint8Array(mem.buffer);
const dv = () => new DataView(mem.buffer);
const str = (p, n) => dec.decode(u8().slice(p, p + n));

function flush(fd, force) {
  let s = outBuf[fd];
  const i = force ? s.length : s.lastIndexOf('\n') + 1;
  if (i > 0) { postMessage({ out: s.slice(0, i), fd }); outBuf[fd] = s.slice(i); }
}

function writeStrings(list, ptrs, buf) {
  const d = dv(), m = u8();
  for (const s of list) {
    d.setUint32(ptrs, buf, true); ptrs += 4;
    const b = enc.encode(s + '\0'); m.set(b, buf); buf += b.length;
  }
  return 0;
}
function sizes(list, cp, sp) {
  const d = dv();
  d.setUint32(cp, list.length, true);
  d.setUint32(sp, list.reduce((a, s) => a + enc.encode(s).length + 1, 0), true);
  return 0;
}

const ENOENT = 44, EBADF = 8, ENOSYS = 52, EINVAL = 28;
function resolve(dirfd, p) {
  const base = dirfd === 3 ? '/w' : (fds.get(dirfd) || {}).path;
  if (base === undefined) return null;
  const parts = (base + '/' + p).split('/');
  const out = [];
  for (const x of parts) { if (x === '' || x === '.') continue; if (x === '..') out.pop(); else out.push(x); }
  return '/' + out.join('/');
}
function isDir(path) { return path === '/w' || [...files.keys()].some((k) => k.startsWith(path + '/')); }
function filestat(buf, kind, size) {
  const d = dv();
  for (let i = 0; i < 64; i += 4) d.setUint32(buf + i, 0, true);
  d.setUint8(buf + 16, kind === 'dir' ? 3 : 4);
  d.setBigUint64(buf + 24, 1n, true);
  d.setBigUint64(buf + 32, BigInt(size), true);
}

const wasi = {
  args_sizes_get: (c, s) => sizes(args, c, s),
  args_get: (p, b) => writeStrings(args, p, b),
  environ_sizes_get: (c, s) => sizes(env, c, s),
  environ_get: (p, b) => writeStrings(env, p, b),
  clock_time_get(id, _prec, out) {
    const ms = id === 0 ? Date.now() : performance.timeOrigin + performance.now();
    dv().setBigUint64(out, BigInt(Math.round(ms * 1e6)), true);
    return 0;
  },
  random_get(p, n) {
    const t = new Uint8Array(n);
    for (let i = 0; i < n; i += 65536) crypto.getRandomValues(t.subarray(i, Math.min(n, i + 65536)));
    u8().set(t, p);
    return 0;
  },
  fd_write(fd, iovs, n, nw) {
    const d = dv(); let total = 0;
    for (let i = 0; i < n; i++) {
      const p = d.getUint32(iovs + 8 * i, true), l = d.getUint32(iovs + 8 * i + 4, true);
      if (fd === 1 || fd === 2) outBuf[fd] += str(p, l);
      total += l;
    }
    if (fd === 1 || fd === 2) flush(fd, false);
    d.setUint32(nw, total, true);
    return fd === 1 || fd === 2 ? 0 : EBADF;
  },
  fd_read(fd, iovs, n, nr) {
    const f = fds.get(fd); if (!f || f.kind !== 'file') return EBADF;
    const d = dv(), m = u8(); let total = 0;
    for (let i = 0; i < n; i++) {
      const p = d.getUint32(iovs + 8 * i, true), l = d.getUint32(iovs + 8 * i + 4, true);
      const k = Math.min(l, f.data.length - f.pos);
      if (k <= 0) break;
      m.set(f.data.subarray(f.pos, f.pos + k), p); f.pos += k; total += k;
      if (k < l) break;
    }
    d.setUint32(nr, total, true);
    return 0;
  },
  fd_seek(fd, off, whence, out) {
    const f = fds.get(fd); if (!f || f.kind !== 'file') return EBADF;
    const o = Number(off);
    const np = whence === 0 ? o : whence === 1 ? f.pos + o : f.data.length + o;
    if (np < 0) return EINVAL;
    f.pos = np; dv().setBigUint64(out, BigInt(np), true);
    return 0;
  },
  fd_close(fd) { return fds.delete(fd) ? 0 : (fd <= 3 ? 0 : EBADF); },
  fd_fdstat_get(fd, buf) {
    const d = dv();
    const kind = fd <= 2 ? 2 : fd === 3 ? 3 : (fds.get(fd) || {}).kind === 'dir' ? 3 : 4;
    if (fd > 3 && !fds.has(fd)) return EBADF;
    d.setUint8(buf, kind); d.setUint16(buf + 2, 0, true);
    d.setBigUint64(buf + 8, 0xffffffffn, true); d.setBigUint64(buf + 16, 0xffffffffn, true);
    return 0;
  },
  fd_filestat_get(fd, buf) {
    if (fd === 3) { filestat(buf, 'dir', 0); return 0; }
    const f = fds.get(fd); if (!f) return EBADF;
    filestat(buf, f.kind, f.kind === 'file' ? f.data.length : 0); return 0;
  },
  fd_filestat_set_times: () => 0,
  fd_prestat_get(fd, buf) {
    if (fd !== 3) return EBADF;
    dv().setUint8(buf, 0); dv().setUint32(buf + 4, 2, true); return 0;
  },
  fd_prestat_dir_name(fd, p, l) { if (fd !== 3) return EBADF; u8().set(enc.encode('/w').subarray(0, l), p); return 0; },
  fd_readdir: () => ENOSYS,
  path_open(dirfd, _df, p, l, oflags, _rb, _ri, _fl, out) {
    const path = resolve(dirfd, str(p, l)); if (path === null) return EBADF;
    if (files.has(path)) { fds.set(nextFd, { kind: 'file', data: files.get(path), pos: 0, path }); }
    else if (isDir(path)) { fds.set(nextFd, { kind: 'dir', path }); }
    else if (oflags & 1) { files.set(path, new Uint8Array(0)); fds.set(nextFd, { kind: 'file', data: new Uint8Array(0), pos: 0, path }); }
    else return ENOENT;
    dv().setUint32(out, nextFd++, true);
    return 0;
  },
  path_filestat_get(dirfd, _fl, p, l, buf) {
    const path = resolve(dirfd, str(p, l)); if (path === null) return EBADF;
    if (files.has(path)) { filestat(buf, 'file', files.get(path).length); return 0; }
    if (isDir(path)) { filestat(buf, 'dir', 0); return 0; }
    return ENOENT;
  },
  path_create_directory: () => 0,
  path_readlink: () => EINVAL,
  path_rename: () => ENOSYS,
  path_unlink_file: () => ENOENT,
  poll_oneoff(inp, outp, n, nev) {
    const d = dv(); let wait = 0;
    for (let i = 0; i < n; i++) {
      const s = inp + 48 * i;
      if (d.getUint8(s + 8) === 0) wait = Math.max(wait, Number(d.getBigUint64(s + 24, true)) / 1e6);
      d.setBigUint64(outp + 32 * i, d.getBigUint64(s, true), true);
      d.setUint16(outp + 32 * i + 8, 0, true); d.setUint8(outp + 32 * i + 10, d.getUint8(s + 8));
    }
    if (wait > 0) Atomics.wait(sleepCell, 0, 0, wait);
    d.setUint32(nev, n, true);
    return 0;
  },
  proc_exit(code) { throw new Exit(code); },
  sched_yield: () => 0,
};

function threadSpawn(arg) {
  const tid = Atomics.add(tidCounter, 0, 1);
  postMessage({ spawn: tid, arg });
  return tid;
}

function instance() {
  return new WebAssembly.Instance(module, {
    env: { memory: mem },
    wasi: { 'thread-spawn': threadSpawn },
    wasi_snapshot_preview1: wasi,
  });
}

onmessage = (e) => {
  const m = e.data;
  if (m.init) {
    ({ mem, module, files, args, env, tidCounter, sleepCell } = m.init);
    files = new Map(Object.entries(files).map(([k, v]) => [k, new Uint8Array(v)]));
    postMessage({ ready: true });
    return;
  }
  if (m.main) {
    isMain = true;
    const t0 = performance.now();
    let code = 0;
    try { instance().exports._start(); } catch (x) { if (x instanceof Exit) code = x.code; else { outBuf[2] += 'trap: ' + x + '\n'; code = 99; } }
    flush(1, true); flush(2, true);
    postMessage({ done: code, ms: performance.now() - t0, memory: mem.buffer.byteLength });
    return;
  }
  if (m.thread !== undefined) {
    try { instance().exports.wasi_thread_start(m.thread, m.arg); } catch (x) {
      if (!(x instanceof Exit)) { outBuf[2] += 'thread trap: ' + x + '\n'; }
    }
    flush(1, true); flush(2, true);
    postMessage({ idle: true });
  }
};
