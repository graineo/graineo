// Table test of demo/wheel-kind.js: typical event sequences of the browsers. usage: node wheel-kind.test.mjs
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const here = path.dirname(fileURLToPath(import.meta.url));
const { state, classify } = createRequire(import.meta.url)(path.join(here, '../demo/wheel-kind.js'));

// [name, [ [t, dx, dy, mode, wdx, wdy] ... ], expected kind of each event (string for all, or array)]
const cases = [
  ['Chrome Windows wheel: notches of 100 px, wheelDelta 120', [[0, 0, 100, 0, 0, -120], [150, 0, 100, 0, 0, -120], [700, 0, -100, 0, 0, 120]], 'wheel'],
  ['Chrome Windows wheel, fast spin (notches 20 ms apart)', [[0, 0, 100, 0, 0, -120], [20, 0, 100, 0, 0, -120], [40, 0, 100, 0, 0, -120]], 'wheel'],
  ['Firefox wheel in lines (deltaMode 1)', [[0, 0, 3, 1, 0, 0], [200, 0, -3, 1, 0, 0]], 'wheel'],
  ['Firefox wheel in pages (deltaMode 2)', [[0, 0, 1, 2, 0, 0]], 'wheel'],
  ['Safari mouse wheel: whole pixels, wheelDelta = -3 x dy = 120 grid', [[0, 0, 40, 0, 0, -120], [300, 0, 40, 0, 0, -120]], 'wheel'],
  ['Firefox/Safari mouse in pixel mode: single event of 100 px', [[0, 0, 100, 0, 0, 0], [400, 0, -100, 0, 0, 0]], 'wheel'],
  ['Chrome Mac trackpad swipe, 16 ms stream with momentum tail', [[0, 0, 1, 0, 0, -3], [16, 0, 4, 0, 0, -12], [32, 0, 12, 0, 0, -36], [48, 0, 40, 0, 0, -120], [64, 0, 33, 0, 0, -99], [80, 0, 20, 0, 0, -60], [96, 0, 9, 0, 0, -27], [112, 0, 3, 0, 0, -9], [200, 0, 1, 0, 0, -3]], 'trackpad'],
  ['trackpad swipe with a 120-grid value inside the stream (40 px = 120)', [[0, 0, 8, 0, 0, -24], [16, 0, 40, 0, 0, -120], [32, 0, 40, 0, 0, -120], [48, 0, 8, 0, 0, -24]], 'trackpad'],
  ['trackpad fast flick: big whole values in the stream', [[0, 0, 5, 0, 0, -15], [16, 0, 60, 0, 0, -180], [32, 0, 100, 0, 0, -300], [48, 0, 80, 0, 0, -240]], 'trackpad'],
  ['trackpad diagonal swipe (horizontal part)', [[0, 6, 4, 0, 18, -12], [16, 8, 5, 0, 24, -15]], 'trackpad'],
  ['Firefox/Safari trackpad: fractional pixels', [[0, 0, 2.5, 0, 0, 0], [16, 0, 7.25, 0, 0, 0], [32, 0, 11.5, 0, 0, 0]], 'trackpad'],
  ['Safari trackpad: whole values below the notch limit', [[0, 0, 2, 0, 0, -6], [16, 0, 9, 0, 0, -27], [32, 0, 16, 0, 0, -48]], 'trackpad'],
  ['synthetic trackpad swipe (DevTools): fractional values although wheelDelta is always 120', [[0, 0, 14.4, 0, 0, -120], [16, 0, 13.9, 0, 0, -120], [32, 0, 13.3, 0, 0, -120], [48, 0, 1.9, 0, 0, -120]], 'trackpad'],
  ['horizontal-only trackpad swipe', [[0, 12, 0, 0, 36, 0], [16, 20, 0, 0, 60, 0]], 'trackpad'],
];

for (const [name, events, want] of cases) {
  const st = state();
  const got = events.map(([t, dx, dy, mode, wdx, wdy]) => classify(st, { t, dx, dy, mode, wdx, wdy }));
  assert.deepEqual(got, events.map(() => want), name + ': ' + got.join(','));
  console.log('ok  ' + name);
}

// a trackpad swipe, a pause, then a wheel notch: the kind follows
{
  const st = state();
  const seq = [[0, 0, 3, 0, 0, -9], [16, 0, 9, 0, 0, -27], [800, 0, 100, 0, 0, -120], [1000, 0, 100, 0, 0, -120]];
  const got = seq.map(([t, dx, dy, mode, wdx, wdy]) => classify(st, { t, dx, dy, mode, wdx, wdy }));
  assert.deepEqual(got, ['trackpad', 'trackpad', 'wheel', 'wheel']);
  console.log('ok  trackpad, pause, wheel');
}
// a notch within the momentum hold of a trackpad swipe still counts as a wheel (clear notch)
{
  const st = state();
  classify(st, { t: 0, dx: 0, dy: 5, mode: 0, wdx: 0, wdy: -15 });
  assert.equal(classify(st, { t: 100, dx: 0, dy: 100, mode: 0, wdx: 0, wdy: -120 }), 'wheel');
  console.log('ok  clear notch after a trackpad swipe');
}
console.log('WHEEL KIND PASSED');
