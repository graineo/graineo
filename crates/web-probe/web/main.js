// Page of the browser probe: loads the wasip1-threads build, preloads the photo into a SharedArrayBuffer,
// runs it in a worker, hands thread spawns to pre-started workers and posts the output to the local server.
'use strict';
const q = new URLSearchParams(location.search);
const threads = Number(q.get('threads') || 1);
// A tiny module with one `f32x4.relaxed_madd`: engines with Relaxed SIMD (Chrome/Edge 114+, Firefox) validate it.
const RELAXED_PROBE = Uint8Array.from(atob('AGFzbQEAAAABBQFgAAF7AwIBAAo9ATsA/QwAAAAAAAAAAAAAAAAAAAAA/QwAAAAAAAAAAAAAAAAAAAAA/QwAAAAAAAAAAAAAAAAAAAAA/YUCCw=='), (c) => c.charCodeAt(0));
const relaxed = WebAssembly.validate(RELAXED_PROBE);
// wasm=auto (default) picks the package: Relaxed SIMD where the engine has it, otherwise the plain SIMD fallback.
const pick = q.get('wasm') || 'auto';
const kind = q.get('kind'), file = q.get('file');
const wasmUrl = pick === 'auto' ? (relaxed ? 'web-probe-relaxed.wasm' : 'web-probe-simd.wasm') : pick;
const logEl = document.getElementById('log');
let out = `RUN\t${kind}\t${file}\tthreads ${threads}\tcrossOriginIsolated ${self.crossOriginIsolated}\tcores ${navigator.hardwareConcurrency}\trelaxed-simd ${relaxed}\twasm ${wasmUrl}\n`;
const log = (s) => { out += s; logEl.textContent = out; };

function leb(b, i) { let r = 0, s = 0, x; do { x = b[i++]; r += (x & 0x7f) * 2 ** s; s += 7; } while (x & 0x80); return [r, i]; }
function memoryLimits(b) {
  let i = 8;
  while (i < b.length) {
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

(async () => {
  const t0 = performance.now();
  const bytes = new Uint8Array(await (await fetch(wasmUrl)).arrayBuffer());
  const module = await WebAssembly.compile(bytes);
  const t1 = performance.now();
  const lim = memoryLimits(bytes);
  const mem = new WebAssembly.Memory({ initial: lim.min, maximum: lim.max, shared: true });
  const raw = new Uint8Array(await (await fetch('/w/' + file)).arrayBuffer());
  const sab = new SharedArrayBuffer(raw.length); new Uint8Array(sab).set(raw);
  const files = { ['/w/' + file]: sab };
  const tidCounter = new Int32Array(new SharedArrayBuffer(4)); tidCounter[0] = 1;
  const sleepCell = new Int32Array(new SharedArrayBuffer(4));
  const args = ['web-probe', kind, '/w/' + file];
  const env = ['GRAINEO_DATA_DIR=/w/data-wasm', 'GRAINEO_NO_XMP=1', 'GRAINEO_GPU=0', 'GRAINEO_NO_DISK_CACHE=1', `RAYON_NUM_THREADS=${threads}`, ...(q.get('env') ? q.get('env').split(';') : [])];
  const init = { mem, module, files, args, env, tidCounter, sleepCell };
  log(`LOAD\twasm ${(bytes.length / 1e6).toFixed(1)} MB\tcompile ${(t1 - t0).toFixed(0)} ms\tmemory min ${lim.min} max ${lim.max} pages\n`);
  const idle = [];
  let peakWorkers = 0;
  const make = () => {
    const w = new Worker('worker.js');
    w.onmessage = (e) => {
      const m = e.data;
      if (m.out !== undefined) log(m.out);
      if (m.spawn !== undefined) { const t = idle.pop() || make(); t.postMessage({ thread: m.spawn, arg: m.arg }); }
      if (m.idle) idle.push(w);
      if (m.done !== undefined) {
        log(`DONE\texit ${m.done}\twall ${m.ms.toFixed(0)} ms\tlinear memory ${(m.memory / 1e6).toFixed(0)} MB\tworkers ${peakWorkers}\n`);
        fetch('/result', { method: 'POST', body: out }).then(() => { document.title = 'done'; });
      }
    };
    w.postMessage({ init });
    peakWorkers++;
    return w;
  };
  for (let k = 0; k < threads + 2; k++) idle.push(make());
  await new Promise((r) => setTimeout(r, 1500)); // let the pre-started workers load
  make().postMessage({ main: true });
})().catch((e) => { log('ERROR ' + e + '\n'); fetch('/result', { method: 'POST', body: out }); });
