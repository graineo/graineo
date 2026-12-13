// One thread of graineo's computing core (wasm32-wasip1-threads, web-app binary engine-worker): a WASI preview1 layer whose
// file calls are synchronous requests to the I/O worker (io-worker.js) over a shared buffer, plus wasi-threads
// (thread-spawn goes to the page, which hands it to an idle worker) and the engine's own imports:
//   graineo.wait_frame / take_frame – block until the interface worker wrote a frame of engine::wire into the shared
//                                     buffer, then copy it into the module
//   graineo.post_frame               – send a frame (results) to the page, which forwards it to the interface
// Every worker of the engine (main loop and threads) has its own request buffer and message port to the I/O worker;
// the file table lives in the I/O worker, so a descriptor opened in one thread works in every other.
'use strict';
let mem, module, args, env, tidCounter, sleepCell, ioPort, ioCtl, cmdCtl, cmdBytes, cells;
const outBuf = { 1: '', 2: '' };
class Exit { constructor(code) { this.code = code; } }
const enc = new TextEncoder();
const dec = new TextDecoder();
const u8 = () => new Uint8Array(mem.buffer);
const dv = () => new DataView(mem.buffer);
const str = (p, n) => dec.decode(u8().slice(p, p + n));

function flush(fd, force) {
  const s = outBuf[fd];
  const i = force ? s.length : s.lastIndexOf('\n') + 1;
  if (i > 0) { postMessage({ out: s.slice(0, i), fd }); outBuf[fd] = s.slice(i); }
}

// Synchronous request to the I/O worker: post the request, wait on the shared cell until it answers.
// ioCtl: [0] state (0 waiting, 1 answered), [1] errno, [2] low 32 bits, [3] high 32 bits, [4] file type, [5] number of
// the request answered. An answer to another request than the one waiting is never taken (logged, waited on).
let ioSeq = 0;
function io(req) {
  const seq = (ioSeq = (ioSeq + 1) | 0);
  Atomics.store(ioCtl, 0, 0);
  ioPort.postMessage({ ...req, seq });
  for (;;) {
    Atomics.wait(ioCtl, 0, 0);
    if (Atomics.load(ioCtl, 5) === seq) break;
    console.error(`io: answer ${Atomics.load(ioCtl, 5)} while waiting for ${seq} (${req.op})`);
    Atomics.store(ioCtl, 0, 0);
  }
  return { err: ioCtl[1], value: (ioCtl[3] >>> 0) * 4294967296 + (ioCtl[2] >>> 0), type: ioCtl[4] };
}

function writeStrings(list, ptrs, buf) {
  const d = dv(), m = u8();
  for (const s of list) { d.setUint32(ptrs, buf, true); ptrs += 4; const b = enc.encode(s + '\0'); m.set(b, buf); buf += b.length; }
  return 0;
}
function sizes(list, cp, sp) {
  const d = dv();
  d.setUint32(cp, list.length, true);
  d.setUint32(sp, list.reduce((a, s) => a + enc.encode(s).length + 1, 0), true);
  return 0;
}
function filestat(buf, type, size) {
  const d = dv();
  for (let i = 0; i < 64; i += 4) d.setUint32(buf + i, 0, true);
  d.setUint8(buf + 16, type);
  d.setBigUint64(buf + 24, 1n, true);
  d.setBigUint64(buf + 32, BigInt(size), true);
}
const EBADF = 8, ENOSYS = 52, EINVAL = 28, EIO = 29;
const FD_WRITE = 1n << 6n;
const iovecs = (iovs, n) => { const d = dv(), r = []; for (let i = 0; i < n; i++) r.push([d.getUint32(iovs + 8 * i, true), d.getUint32(iovs + 8 * i + 4, true)]); return r; };

const wasi = {
  args_sizes_get: (c, s) => sizes(args, c, s),
  args_get: (p, b) => writeStrings(args, p, b),
  environ_sizes_get: (c, s) => sizes(env, c, s),
  environ_get: (p, b) => writeStrings(env, p, b),
  clock_res_get(_id, out) { dv().setBigUint64(out, 1000n, true); return 0; },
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
    let total = 0;
    for (const [p, l] of iovecs(iovs, n)) {
      if (fd === 1 || fd === 2) { outBuf[fd] += str(p, l); total += l; continue; }
      const r = io({ op: 'write', fd, ptr: p, len: l });
      if (r.err) return r.err;
      total += r.value;
    }
    if (fd === 1 || fd === 2) flush(fd, false);
    dv().setUint32(nw, total, true);
    return 0;
  },
  fd_read(fd, iovs, n, nr) {
    let total = 0;
    for (const [p, l] of iovecs(iovs, n)) {
      const r = io({ op: 'read', fd, ptr: p, len: l });
      if (r.err) return r.err;
      if (r.value > l) { console.error(`io: read of ${l} answered ${r.value}`); return EIO; }
      total += r.value;
      if (r.value < l) break;
    }
    dv().setUint32(nr, total, true);
    return 0;
  },
  fd_pread(fd, iovs, n, off, nr) {
    let total = 0, pos = Number(off);
    for (const [p, l] of iovecs(iovs, n)) {
      const r = io({ op: 'read', fd, ptr: p, len: l, at: pos });
      if (r.err) return r.err;
      if (r.value > l) { console.error(`io: read of ${l} at ${pos} answered ${r.value}`); return EIO; }
      total += r.value; pos += r.value;
      if (r.value < l) break;
    }
    dv().setUint32(nr, total, true);
    return 0;
  },
  fd_seek(fd, off, whence, out) {
    const r = io({ op: 'seek', fd, off: Number(off), whence });
    if (r.err) return r.err;
    dv().setBigUint64(out, BigInt(r.value), true);
    return 0;
  },
  fd_tell(fd, out) { return wasi.fd_seek(fd, 0n, 1, out); },
  fd_close(fd) { if (fd <= 3) return 0; return io({ op: 'close', fd }).err; },
  fd_fdstat_get(fd, buf) {
    let type;
    if (fd <= 2) type = 2; else if (fd === 3) type = 3; else { const r = io({ op: 'fstat', fd }); if (r.err) return r.err; type = r.type; }
    const d = dv();
    d.setUint8(buf, type); d.setUint16(buf + 2, 0, true);
    d.setBigUint64(buf + 8, 0xffffffffn, true); d.setBigUint64(buf + 16, 0xffffffffn, true);
    return 0;
  },
  fd_fdstat_set_flags: () => 0,
  fd_filestat_get(fd, buf) {
    if (fd <= 2) { filestat(buf, 2, 0); return 0; }
    if (fd === 3) { filestat(buf, 3, 0); return 0; }
    const r = io({ op: 'fstat', fd });
    if (r.err) return r.err;
    filestat(buf, r.type, r.value);
    return 0;
  },
  fd_filestat_set_size(fd, size) { return io({ op: 'truncate', fd, size: Number(size) }).err; },
  fd_filestat_set_times: () => 0,
  fd_sync: () => 0,
  fd_datasync: () => 0,
  fd_advise: () => 0,
  fd_allocate: () => 0,
  fd_prestat_get(fd, buf) { if (fd !== 3) return EBADF; dv().setUint8(buf, 0); dv().setUint32(buf + 4, 1, true); return 0; },
  fd_prestat_dir_name(fd, p, l) { if (fd !== 3) return EBADF; u8().set(enc.encode('/').subarray(0, l), p); return 0; },
  fd_readdir(fd, p, l, cookie, used) {
    const r = io({ op: 'readdir', fd, ptr: p, len: l, cookie: Number(cookie) });
    if (r.err) return r.err;
    dv().setUint32(used, r.value, true);
    return 0;
  },
  path_open(dirfd, _dirflags, p, l, oflags, rights, _inh, _fdflags, out) {
    const r = io({ op: 'open', dirfd, path: str(p, l), oflags, write: (BigInt(rights) & FD_WRITE) !== 0n });
    if (r.err) return r.err;
    dv().setUint32(out, r.value, true);
    return 0;
  },
  path_filestat_get(dirfd, _flags, p, l, buf) {
    const r = io({ op: 'stat', dirfd, path: str(p, l) });
    if (r.err) return r.err;
    filestat(buf, r.type, r.value);
    return 0;
  },
  path_filestat_set_times: () => 0,
  path_create_directory(dirfd, p, l) { return io({ op: 'mkdir', dirfd, path: str(p, l) }).err; },
  path_unlink_file(dirfd, p, l) { return io({ op: 'unlink', dirfd, path: str(p, l) }).err; },
  path_remove_directory(dirfd, p, l) { return io({ op: 'rmdir', dirfd, path: str(p, l) }).err; },
  path_rename(fd, p, l, fd2, p2, l2) { return io({ op: 'rename', dirfd: fd, path: str(p, l), dirfd2: fd2, path2: str(p2, l2) }).err; },
  path_readlink: () => EINVAL,
  path_symlink: () => ENOSYS,
  path_link: () => ENOSYS,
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
  proc_raise: () => ENOSYS,
  sched_yield: () => 0,
};

const graineo = {
  // Frame buffer: cmdCtl [0] state (1 = a frame is there), [1] length; bytes in cmdBytes (engine::frame::Frame::to_bytes)
  wait_frame() {
    while (Atomics.load(cmdCtl, 0) !== 1) Atomics.wait(cmdCtl, 0, 0);
    return cmdCtl[1];
  },
  take_frame(ptr) {
    u8().set(cmdBytes.subarray(0, cmdCtl[1]), ptr);
    Atomics.store(cmdCtl, 0, 0);
    postMessage({ took: true });
  },
  // live values (engine::cell): slots in the shared cell buffer – the interface allocates the lower half, the core the
  // upper half for values it mirrors (the installed Sigma base)
  cell_load(slot) { return Atomics.load(cells, slot); },
  cell_store(slot, v) { Atomics.store(cells, slot, v); },
  cell_add(slot, v) { return Atomics.add(cells, slot, v); },
  cell_count() { return cells.length; },
  post_frame(p, l) {
    flush(1, true); flush(2, true);
    const frame = u8().slice(p, p + l).buffer; // copy out of the shared memory (transferable)
    postMessage({ frame }, [frame]);
  },
};

// the last panic message of the engine's hook in a piece of stderr (its first line and what follows)
function lastPanic(s) {
  const i = s.lastIndexOf('graineo engine panic');
  return i < 0 ? '' : s.slice(i).trim();
}

function threadSpawn(arg) {
  const tid = Atomics.add(tidCounter, 0, 1);
  postMessage({ spawn: tid, arg });
  return tid;
}

// Every i32 of these imports is unsigned (pointers, lengths, descriptors, flags), but JS receives an i32 as a signed
// number: once the memory grew past 2 GB (an sd Quattro H open, several photos loaded) a pointer arrived negative and
// `Uint8Array.set` / `DataView` threw "offset is out of bounds" – the whole core stopped. `>>> 0` makes them unsigned
// (64-bit values arrive as BigInt and stay as they are).
function unsigned(table) {
  const out = {};
  for (const [name, f] of Object.entries(table)) out[name] = (...a) => f(...a.map((x) => (typeof x === 'number' ? x >>> 0 : x)));
  return out;
}
const wasiU = unsigned(wasi);
const graineoU = unsigned(graineo);

function instance() {
  // functions of WASI the module imports but this layer does not offer answer ENOSYS (and say so once)
  const imports = { env: { memory: mem }, wasi: { 'thread-spawn': threadSpawn }, wasi_snapshot_preview1: { ...wasiU }, graineo: graineoU };
  for (const im of WebAssembly.Module.imports(module)) {
    if (im.module === 'wasi_snapshot_preview1' && !(im.name in imports.wasi_snapshot_preview1)) {
      imports.wasi_snapshot_preview1[im.name] = () => { outBuf[2] += `wasi: ${im.name} not offered\n`; return ENOSYS; };
    }
  }
  return new WebAssembly.Instance(module, imports);
}

onmessage = (e) => {
  const m = e.data;
  if (m.init) {
    ({ mem, module, args, env, tidCounter, sleepCell, ioPort, ioCtl, cmdCtl } = m.init);
    if (m.init.cmdBuf) cmdBytes = new Uint8Array(m.init.cmdBuf);
    cells = new BigInt64Array(m.init.cellBuf);
    postMessage({ ready: true });
    return;
  }
  if (m.main) {
    let code = 0, trap;
    // the panic hook (engine-worker.rs) wrote its message to stderr just before the trap: it goes along to the error page
    const inst = instance();
    postMessage({ running: true }); // the page tells the interface that a restarted core is there
    try { inst.exports._start(); } catch (x) { if (x instanceof Exit) code = x.code; else { trap = lastPanic(outBuf[2]) || String(x); outBuf[2] += 'trap: ' + x + '\n' + (x.stack || '') + '\n'; code = 99; } }
    flush(1, true); flush(2, true);
    postMessage({ done: code, trap, memory: mem.buffer.byteLength });
    return;
  }
  if (m.thread !== undefined) {
    let trap;
    try { instance().exports.wasi_thread_start(m.thread, m.arg); } catch (x) {
      // a panic of this thread: its message is in stderr already, its job ended through the hook. The locks the thread
      // held stay taken (no unwinding): the page replaces the whole core (main.js, engineStopped)
      if (!(x instanceof Exit)) { trap = lastPanic(outBuf[2]) || String(x); outBuf[2] += `thread ${m.thread} trap: ${x}\n`; }
    }
    flush(1, true); flush(2, true);
    postMessage(trap ? { trap } : { idle: true });
  }
};
