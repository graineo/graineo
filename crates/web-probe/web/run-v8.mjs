// Runs the WASI build (wasm32-wasip1) of web-probe in V8 (same wasm engine as Chrome) through node:wasi.
// usage: node run-v8.mjs <wasm> <workdir> <args...>
import { readFile } from 'node:fs/promises';
import { WASI } from 'node:wasi';
const [wasmPath, dir, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: ['web-probe', ...args],
  env: { GRAINEO_DATA_DIR: '/w/data-wasm', GRAINEO_NO_XMP: '1', GRAINEO_GPU: '0', GRAINEO_NO_DISK_CACHE: '1' },
  preopens: { '/w': dir },
  returnOnExit: true,
});
const t0 = performance.now();
const module = await WebAssembly.compile(await readFile(wasmPath));
const t1 = performance.now();
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
const code = wasi.start(instance);
console.log(`V8\tcompile ${(t1 - t0).toFixed(0)} ms\tmemory ${(instance.exports.memory.buffer.byteLength / 1e6).toFixed(0)} MB\texit ${code}`);
