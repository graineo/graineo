// Interface worker: runs graineo (the app built for wasm32-unknown-unknown, src/web_runner.rs) on the OffscreenCanvas
Error.stackTraceLimit = 60;
// the page transferred, draws with WebGPU, takes input events from the page and paints frames on demand.
// Frames of engine::wire from the interface are queued here and written one at a time into the engine's shared
// buffer whenever the engine took the previous one; frames from the engine arrive as messages.
// the bindings are loaded with the module (their name carries a content hash in the delivered form, build.sh pack)
let ui;

let cmdCtl, cmdBytes, scheduled = false, timer = 0;
const queue = [];

function sendNext() {
  if (!cmdCtl || Atomics.load(cmdCtl, 0) !== 0 || queue.length === 0) return;
  const b = queue.shift();
  if (b.length > cmdBytes.length) { console.error(`engine frame of ${b.length} bytes is larger than the buffer`); sendNext(); return; }
  cmdBytes.set(b);
  cmdCtl[1] = b.length;
  Atomics.store(cmdCtl, 0, 1);
  Atomics.notify(cmdCtl, 0);
}

function post(bytes) {
  queue.push(bytes.slice());
  sendNext();
  request();
}

// A panic in the interface module aborts it (wasm without unwinding: JS sees `RuntimeError: unreachable`); its hook
// left the message, the place and the Rust calls in self.__graineoPanic (web_runner.rs). Every call into the module
// goes through `guard`: after the first failure the page shows the error page and the module is never called again
// (its state is broken – a mutex held by the aborted call, half-done frames).
let dead = false;
let started = false;
const early = [];
function guard(what, f) {
  if (dead) return undefined;
  try { return f(); } catch (x) {
    dead = true;
    const msg = self.__graineoPanic || String(x);
    console.error(`graineo interface stopped (${what}): ${msg}`);
    postMessage({ to: 'main', op: 'fatal', msg, what });
    return undefined;
  }
}

let lastCursor = '';
let painted = false; // the page keeps its start screen until the first frame is drawn
// ?perf: frames drawn and time inside the module per second, to the page log (frame cost of a package variant)
const perf = { on: false, frames: 0, ms: 0, worst: 0, since: 0 };
function frame() {
  scheduled = false;
  const t = perf.on ? performance.now() : 0;
  const r = guard('frame', () => JSON.parse(ui.frame()));
  if (perf.on) {
    const now = performance.now(), d = now - t;
    perf.frames++; perf.ms += d; perf.worst = Math.max(perf.worst, d);
    if (now - perf.since >= 1000) {
      postMessage({ to: 'main', op: 'perf', frames: perf.frames, ms: perf.ms, worst: perf.worst });
      Object.assign(perf, { frames: 0, ms: 0, worst: 0, since: now });
    }
  }
  if (!r) return;
  if (r.cursor && r.cursor !== lastCursor) { lastCursor = r.cursor; postMessage({ to: 'main', op: 'cursor', cursor: r.cursor }); }
  for (const op of r.page || []) {
    // requests of the interface: `asset:<name>` for this worker, objects (storage, folder) and other words for the page
    if (typeof op === 'string' && op.startsWith('asset:')) fetchAsset(op.slice(6));
    else postMessage({ to: 'main', op });
  }
  if (!painted) { painted = true; postMessage({ to: 'main', op: 'painted' }); }
  clearTimeout(timer);
  if (r.repaint === 0) request();
  else if (r.repaint > 0) timer = setTimeout(request, Math.min(r.repaint, 1000));
}
// files the interface loads when needed (src/web_assets.rs: other languages, the Japanese font), served next to the
// packages (pack.py: assets-<hash>/); a file that cannot be fetched is delivered empty (the interface goes on without it)
let assetBase = 'pkg/assets/';
async function fetchAsset(name) {
  let bytes = new Uint8Array(0);
  try {
    const r = await fetch(assetBase + name);
    if (r.ok) bytes = new Uint8Array(await r.arrayBuffer());
    else console.error(`asset ${name}: HTTP ${r.status}`);
  } catch (x) { console.error(`asset ${name}: ${x}`); }
  guard('asset', () => ui.asset(name, bytes));
  request();
}

function request() {
  if (scheduled || dead) return;
  scheduled = true;
  (self.requestAnimationFrame || ((f) => setTimeout(f, 16)))(frame);
}

onmessage = async (e) => {
  const m = e.data;
  if (m.init) {
    const t0 = performance.now();
    ui = await import(m.init.js || './pkg/graineo.js');
    await ui.default({ module_or_path: m.init.wasm }); // compiled by the page while it arrived (probe.js, with progress)
    cmdCtl = m.init.cmdCtl; cmdBytes = new Uint8Array(m.init.cmdBuf);
    perf.on = !!m.init.perf; perf.since = performance.now();
    if (m.init.assets) assetBase = new URL(m.init.assets, location.href).href;
    try {
      await ui.start(m.init.canvas, m.init.w, m.init.h, m.init.dpr, post, m.init.cellBuf, m.init.store || '{}');
      postMessage({ to: 'main', op: 'ready', ms: performance.now() - t0 });
    } catch (x) {
      dead = true;
      postMessage({ to: 'main', op: 'fatal', msg: self.__graineoPanic || String(x), what: 'start' });
      return;
    }
    // test hook (?uipanic=<s>): a panic in the interface that many seconds after start – checks the error page
    if (m.init.uiPanic) setTimeout(() => guard('test', () => ui.test_panic()), m.init.uiPanic * 1000);
    started = true;
    for (const x of early.splice(0)) onmessage(x);
    request();
    return;
  }
  // input, engine frames and the folder can arrive before the module is set up (init and start are awaited): they wait
  if (!started && !m.took) { early.push(e); return; }
  if (m.ev) { guard('event', () => ui.event(JSON.stringify(m.ev))); request(); return; }
  if (m.frame) { guard('engine frame', () => ui.engine_frame(new Uint8Array(m.frame))); request(); return; }
  if (m.filmFetch) { guard('film', () => ui.film_fetch(JSON.stringify(m.filmFetch))); request(); return; }
  if (m.storeEvent) { guard('storage', () => ui.store_event(JSON.stringify(m.storeEvent))); request(); return; }
  if (m.pickCancelled) { guard('folder', () => ui.folder_cancelled()); request(); return; }
  if (m.weaker) { guard('browser', () => ui.browser_weaker()); request(); return; }
  if (m.mounted) { guard('folder', () => ui.folder_mounted(JSON.stringify(m.mounted))); request(); return; }
  if (m.took) { sendNext(); return; }
  if (m.engineRestart) {
    // a new core with its own frame slot: the frames queued for the old core are dropped (the wire ends or resends
    // their jobs), frames go to the new slot from now on
    queue.length = 0;
    cmdCtl = m.engineRestart.cmdCtl; cmdBytes = new Uint8Array(m.engineRestart.cmdBuf);
    guard('engine restart', () => ui.engine_restarted());
    request();
    return;
  }
  if (m.engineRunning) { guard('engine restart', () => ui.engine_running()); request(); return; }
};
