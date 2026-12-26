// Browser check before the large wasm files are loaded (a few KB, runs first). Tests what the browser version needs:
// essential = WebGPU (page and a dedicated worker with OffscreenCanvas), cross-origin isolation + SharedArrayBuffer,
// shared wasm memory (threads), OffscreenCanvas. Anything essential missing: a page saying what is missing and which
// browsers work; the app is not loaded. Minor gaps (folder dialog, little memory, few cores): the app loads with a note.
// Then both wasm files are fetched and compiled while they arrive (WebAssembly.compileStreaming: the browser compiles
// during the download and keeps the compiled code in its cache for the next visit), with a progress bar in two steps
// ("load program" with MB, "start"); main.js takes the compiled modules from `window.__probe`.
// The names and sizes come from pkg/manifest.json (build.sh pack: names with content hash, precompressed): the bar
// counts the unpacked bytes against the manifest's raw sizes (Content-Length would be the compressed size), the note
// under it says how much the first visit transfers. Without a manifest (development build) the plain names are used.
// The wasm features the engine is built with are checked by validating tiny modules (one instruction each):
// SIMD128, threads (shared memory + atomics), bulk memory are essential; Relaxed SIMD only picks the package
// (engine-worker.wasm with it, engine-worker-simd.wasm without, e.g. Safari).
// Test parameter ?probe=nogpu,noworkergpu,nosab,nothreads,nooffscreen,nopicker,lowmem,nosimd,nobulk,norelaxed
// simulates failures (norelaxed = an engine without Relaxed SIMD, as Safari); ?wasm=<url> loads another engine package.
// Both are test parameters: only a page served from this computer (127.0.0.1/localhost) reads them, as main.js.
'use strict';
(() => {
  const q = new URLSearchParams(location.search);
  const LOCAL = ['127.0.0.1', 'localhost'].includes(location.hostname);
  const testParam = (name) => (LOCAL ? q.get(name) : null);
  const sim = new Set((testParam('probe') || '').split(',').filter(Boolean));
  const de = /^de\b/i.test(navigator.language || '');
  const L = de ? {
    checking: 'Prüfe Browser …', starting: 'Starte …', missing: 'Dieser Browser kann graineo nicht ausführen.', lacks: 'Es fehlt:',
    works: 'Geht mit: Chrome oder Edge ab Version 113, Safari ab 26 oder Firefox (64 Bit) mit WebGPU (Desktop).', desktop: 'Oder die Desktop-App für macOS, Windows und Linux:',
    loading: 'Programm laden', step1: '1/2', starting2: 'Starten', step2: '2/2',
    first: (mb) => `Erster Start: einmalig ca. ${mb} MB, danach aus dem Browser-Cache`, cached: 'aus dem Browser-Cache',
    net: 'Bitte die Internetverbindung prüfen und neu laden.',
    lowmem: 'Zu wenig Arbeitsspeicher: graineo braucht bis zu 4 GB für den Rechenkern. Andere Tabs oder Programme schließen und neu laden.',
    note: 'Hinweis:', picker: 'In diesem Browser werden Ordner nur gelesen; Änderungen speichert graineo im Browser',
    mem: 'wenig Arbeitsspeicher', cores: 'wenige Prozessorkerne', gpu: 'WebGPU', wgpu: 'WebGPU im Worker',
    sab: 'Cross-Origin-Isolation / SharedArrayBuffer', thr: 'WebAssembly-Threads', off: 'OffscreenCanvas',
    simd: 'WebAssembly-SIMD', bulk: 'WebAssembly-Bulk-Memory',
    failed: 'Laden fehlgeschlagen.', reload: 'Neu laden',
  } : {
    checking: 'Checking browser …', starting: 'Starting …', missing: 'This browser cannot run graineo.', lacks: 'Missing:',
    works: 'Works with: Chrome or Edge 113 or later, Safari 26 or later, or 64-bit Firefox with WebGPU (desktop).', desktop: 'Or the desktop app for macOS, Windows and Linux:',
    loading: 'Loading program', step1: '1/2', starting2: 'Starting', step2: '2/2',
    first: (mb) => `First start: about ${mb} MB once, then from the browser cache`, cached: 'from the browser cache',
    net: 'Please check the internet connection and reload.',
    lowmem: 'Not enough memory: graineo needs up to 4 GB for its computing core. Close other tabs or programs and reload.',
    note: 'Note:', picker: 'in this browser folders are read only; graineo keeps changes in the browser',
    mem: 'little memory', cores: 'few processor cores', gpu: 'WebGPU', wgpu: 'WebGPU in a worker',
    sab: 'Cross-origin isolation / SharedArrayBuffer', thr: 'WebAssembly threads', off: 'OffscreenCanvas',
    simd: 'WebAssembly SIMD', bulk: 'WebAssembly bulk memory',
    failed: 'Loading failed.', reload: 'Reload',
  };
  const DESKTOP = 'https://graineo.github.io';
  const box = document.getElementById('probe');
  // the start screen's frame (wordmark, bar, status line) is static in index.html; only its texts change
  const bar = box.querySelector('.probe-bar'), barFill = bar.querySelector('i');
  const statusEl = box.querySelector('.probe-status'), dimEl = box.querySelector('.probe-dim');
  const status = (text, pct, dim) => {
    bar.classList.toggle('off', pct == null);
    if (pct != null) barFill.style.width = `${pct}%`;
    statusEl.textContent = text; dimEl.innerHTML = dim || '';
  };
  const esc = (t) => String(t).replace(/[&<>"]/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[ch]);
  const show = (html) => { bar.classList.add('off'); statusEl.innerHTML = html; dimEl.innerHTML = ''; };
  window.__probeLoaded = true; // index.html: the script ran (an old browser fails before this line)
  status(L.checking, 0);

  const withTimeout = (p, ms) => Promise.race([p, new Promise((r) => setTimeout(() => r(null), ms))]);
  async function gpuHere() {
    if (sim.has('nogpu') || !navigator.gpu) return false;
    try { return !!(await withTimeout(navigator.gpu.requestAdapter(), 5000)); } catch (_) { return false; }
  }
  // a dedicated worker with an OffscreenCanvas and a WebGPU context – where the interface draws
  function gpuWorker() {
    if (sim.has('noworkergpu') || sim.has('nogpu')) return Promise.resolve(false);
    const src = `onmessage = async () => { let ok = false; try {
      const a = navigator.gpu && await navigator.gpu.requestAdapter();
      ok = !!a && typeof OffscreenCanvas === 'function' && !!new OffscreenCanvas(4, 4).getContext('webgpu');
    } catch (_) {} postMessage(ok); };`;
    try {
      const url = URL.createObjectURL(new Blob([src], { type: 'text/javascript' }));
      const w = new Worker(url);
      const p = new Promise((r) => { w.onmessage = (e) => r(e.data === true); w.onerror = () => r(false); });
      w.postMessage(0);
      return withTimeout(p, 5000).then((ok) => { w.terminate(); URL.revokeObjectURL(url); return !!ok; });
    } catch (_) { return Promise.resolve(false); }
  }
  // tiny modules, one feature each: v128.const; shared memory + i32.atomic.load; memory.fill; f32x4.relaxed_madd
  const WASM = {
    simd: 'AGFzbQEAAAABBQFgAAF7AwIBAAoWARQA/QwAAAAAAAAAAAAAAAAAAAAACw==',
    thr: 'AGFzbQEAAAABBAFgAAADAgEABQQBAwEBCgsBCQBBAP4QAgAaCw==',
    bulk: 'AGFzbQEAAAABBAFgAAADAgEABQMBAAEKDQELAEEAQQBBAPwLAAs=',
    relaxed: 'AGFzbQEAAAABCAFgA3t7ewF7AwIBAAoNAQsAIAAgASAC/YUCCw==',
  };
  const wasmHas = (k) => {
    if (sim.has('no' + k) || (k === 'thr' && sim.has('nothreads'))) return false;
    try { return WebAssembly.validate(Uint8Array.from(atob(WASM[k]), (c) => c.charCodeAt(0))); } catch (_) { return false; }
  };
  function threads() {
    if (!wasmHas('thr')) return false;
    try { return new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true }).buffer instanceof SharedArrayBuffer; } catch (_) { return false; }
  }

  async function check() {
    const res = {
      sab: !sim.has('nosab') && self.crossOriginIsolated === true && typeof SharedArrayBuffer === 'function',
      thr: threads(),
      simd: wasmHas('simd'),
      bulk: wasmHas('bulk'),
      relaxed: wasmHas('relaxed'),
      off: !sim.has('nooffscreen') && typeof OffscreenCanvas === 'function' && !!HTMLCanvasElement.prototype.transferControlToOffscreen,
      gpu: await gpuHere(),
    };
    res.wgpu = res.gpu && res.off ? await gpuWorker() : false;
    const missing = ['gpu', 'wgpu', 'sab', 'thr', 'simd', 'bulk', 'off'].filter((k) => !res[k]);
    if (missing.includes('gpu')) missing.splice(missing.indexOf('wgpu'), 1); // no WebGPU at all: say it once
    const mem = sim.has('lowmem') ? 2 : navigator.deviceMemory;
    const cores = sim.has('lowmem') ? 2 : navigator.hardwareConcurrency;
    const minor = [];
    if (sim.has('nopicker') || !window.showDirectoryPicker) minor.push('picker');
    if (mem && mem < 8) minor.push('mem');
    if (cores && cores < 4) minor.push('cores');
    return { res, missing, minor, mem, cores };
  }

  function blocked(missing) {
    show(`<div class="probe-block"><b>${L.missing}</b><br><br>${L.lacks}<ul>${missing.map((k) => `<li>${L[k]}</li>`).join('')}</ul>`
      + `${L.works}<br><br>${L.desktop}<br><a href="${DESKTOP}">${DESKTOP.replace('https://', '')}</a></div>`);
  }

  const fmt = (n) => (n / 1e6).toFixed(n < 10e6 ? 1 : 0);
  // The package names and sizes (build.sh pack); null for a development build with plain names.
  async function manifest() {
    if (testParam('wasm')) return null; // ?wasm=<url> (local test): a given engine package, plain names
    try { const r = await fetch('pkg/manifest.json', { cache: 'no-cache' }); return r.ok ? await r.json() : null; } catch (_) { return null; }
  }
  // Fetches and compiles the packages at the same time. compileStreaming takes the response itself (so the browser can
  // also cache the compiled code); a clone of it is read only to count the bytes for the bar. `parts`: [{ url, raw }]
  // with raw = unpacked size, 0 when unknown (then Content-Length). Returns [{ module, head }] (head: the first 64 KB,
  // main.js reads the engine's memory limits from them).
  async function compileAll(parts, dim) {
    const got = parts.map(() => 0), total = parts.map((p) => p.raw || 0);
    let last = 0;
    // MB shown as they come over the network: the unpacked bytes scaled by the package's compression (manifest)
    const wire = (i, n) => (parts[i].raw && parts[i].br ? (n * parts[i].br) / parts[i].raw : n);
    const paint = () => {
      const t = total.reduce((a, b) => a + b, 0), g = got.reduce((a, b) => a + b, 0);
      const pct = t ? Math.min(100, Math.floor((g / t) * 100)) : 0;
      const wg = got.reduce((a, n, i) => a + wire(i, n), 0), wt = total.reduce((a, n, i) => a + wire(i, n), 0);
      status(`${L.loading} ${t ? `${pct} %` : ''}`, pct * 0.9, `${L.step1} · ${fmt(wg)}${t ? ' / ' + fmt(wt) : ''} MB${dim}`);
    };
    const one = async (p, i) => {
      const r = await fetch(p.url);
      if (!r.ok) throw new Error(`${p.url}: HTTP ${r.status}`);
      if (!total[i] && !r.headers.get('Content-Encoding')) total[i] = Number(r.headers.get('Content-Length')) || 0;
      const head = new Uint8Array(64 << 10);
      let headLen = 0;
      const count = (async () => {
        const rd = r.clone().body.getReader();
        for (;;) {
          const { done, value } = await rd.read();
          if (done) break;
          if (headLen < head.length) { const n = Math.min(value.length, head.length - headLen); head.set(value.subarray(0, n), headLen); headLen += n; }
          got[i] += value.length;
          const now = performance.now();
          if (now - last > 100) { last = now; paint(); }
        }
      })();
      // compileStreaming needs Content-Type application/wasm; a server without it gets the plain way
      const streaming = WebAssembly.compileStreaming && /application\/wasm/.test(r.headers.get('Content-Type') || '');
      const module = streaming ? await WebAssembly.compileStreaming(r) : await WebAssembly.compile(await r.arrayBuffer());
      await count;
      return { module, head: head.subarray(0, headLen) };
    };
    paint();
    const out = await Promise.all(parts.map(one));
    paint();
    return out;
  }
  // bytes that came over the network for these urls (0 = all from the browser cache); null when the browser does not say
  function transferred(urls) {
    let sum = 0;
    for (const u of urls) {
      const e = performance.getEntriesByName(new URL(u, location.href).href).pop();
      if (!e || e.transferSize === undefined) return null;
      sum += e.transferSize;
    }
    return sum;
  }

  window.__probe = (async () => {
    const t0 = performance.now();
    const c = await check();
    window.__probeResult = { ...c, ms: performance.now() - t0 };
    if (c.missing.length) { blocked(c.missing); return new Promise(() => {}); } // the app is not loaded
    const noteText = c.minor.length ? `${L.note} ${c.minor.map((k) => L[k]).join(', ')}` : '';
    const note = noteText ? `<br>${noteText}` : '';
    try {
      // the engine package matching the browser: Relaxed SIMD (fused multiply-add) where validated, else SIMD128 only
      const man = await manifest();
      const eng = man && (c.res.relaxed ? man.engine : man.engineSimd || man.engine);
      const engineUrl = testParam('wasm') || (eng ? `pkg/${eng.file}` : c.res.relaxed ? 'pkg/engine-worker.wasm' : 'pkg/engine-worker-simd.wasm');
      const uiUrl = man && man.ui ? `pkg/${man.ui.file}` : 'pkg/graineo_bg.wasm';
      const uiJs = man && man.uiJs ? `./pkg/${man.uiJs.file}` : './pkg/graineo.js';
      // what the first visit transfers (brotli sizes; gzip-only servers send a little more)
      const firstMb = man && eng && man.ui ? Math.round((eng.br + man.ui.br + (man.uiJs ? man.uiJs.br : 0)) / 1e6) : 0;
      const dim = `${firstMb ? `<br>${L.first(firstMb)}` : ''}${note}`;
      const [engine, ui] = await compileAll([{ url: engineUrl, raw: eng ? eng.raw : 0, br: eng ? eng.br : 0 }, { url: uiUrl, raw: man && man.ui ? man.ui.raw : 0, br: man && man.ui ? man.ui.br : 0 }], dim);
      const net = transferred([engineUrl, uiUrl]);
      const from = net === 0 ? `<br>${L.cached}` : firstMb ? `<br>${L.first(firstMb)}` : '';
      window.__probeResult.load = { ms: performance.now() - t0, transferred: net, engineUrl, uiUrl };
      status(`${L.starting2} …`, 95, `${L.step2}${from}${note}`);
      return { engine: engine.module, engineHead: engine.head, engineUrl, ui: ui.module, uiJs, film: man && man.film, assets: man && man.assets ? `pkg/${man.assets.dir}/` : 'pkg/assets/', minor: c.minor, hide: () => {
        // the interface has drawn its first frame: fade the start screen out
        status(`${L.starting2} …`, 100, `${L.step2}${from}${note}`);
        box.classList.add('fade');
        setTimeout(() => { box.style.display = 'none'; }, 500);
        if (!noteText) return;
        const toast = document.getElementById('probe-toast'); // minor gaps stay visible for a moment
        toast.textContent = noteText; toast.style.display = 'block';
        setTimeout(() => { toast.style.display = 'none'; }, 8000);
      } };
    } catch (x) {
      // a failed download (TypeError of fetch, HTTP status) says so; a compile error points at the browser
      const netErr = x instanceof TypeError || /HTTP \d/.test(String(x));
      const hint = netErr ? L.net : x instanceof RangeError ? L.lowmem : '';
      show(`<div><b>${L.failed}</b><br><br>${hint ? hint + '<br><br>' : ''}<span class="probe-dim">${esc(String(x))}</span><br><button id="probe-reload" type="button">${L.reload}</button></div>`);
      document.getElementById('probe-reload').onclick = () => location.reload();
      return new Promise(() => {});
    }
  })();
})();
