// Which device a browser wheel event comes from: a real mouse wheel ("wheel") or a trackpad / its momentum
// ("trackpad"). Browsers do not say. The interface needs it (a mouse wheel zooms the photo, a trackpad swipe pans
// it), as the desktop app gets it from the system. Pure function over one event and a small state; the page calls
// it for every wheel event and hands the result to the interface worker (`src`). Test: scripts/wheel-kind.test.mjs.
//
// Evidence, in this order:
//   1. deltaMode lines/pages (Firefox, Windows): a wheel.
//   2. A trackpad streams events about every 16 ms. An event that follows a trackpad event within TRACKPAD_STREAM
//      ms is a trackpad (the swipe goes on), and so is a small one within HOLD ms of such a stream (momentum tail):
//      the kind only changes after a pause or with a clear notch.
//   3. wheelDelta (Chrome, Safari): a notch of a wheel is a whole-number deltaY with wheelDeltaY a multiple of 120 and
//      no horizontal part; Chrome on Mac reports trackpads as -3 x delta, which is rarely a multiple of 120 and only
//      counts as a notch when the event stands alone (rule 2). Fractional values are never a notch.
//   4. A single event of at least NOTCH_MIN pixels, whole number, without horizontal part (Firefox/Safari in pixel
//      mode with a mouse): a notch.
//   5. Everything else (small or fractional values, a horizontal part): trackpad.
// Known limit: a mouse wheel that a browser reports in small pixel steps (some Mac mice in Chrome) looks like a
// slow trackpad swipe; there is no signal to tell them apart.
(function () {
  'use strict';
  const TRACKPAD_STREAM = 40; // ms between two events of one swipe (about two frames)
  const HOLD = 300;           // ms after the last trackpad event during which small values stay a trackpad
  const NOTCH_MIN = 50;       // px: smaller whole-number steps are slow trackpad swipes

  function state() { return { kind: 'trackpad', t: -Infinity }; }

  /** e: { dx, dy, mode, wdx, wdy (wheelDeltaX/Y, may be undefined), t (ms, event.timeStamp) }. Returns 'wheel' | 'trackpad'. */
  function classify(st, e) {
    const gap = e.t - st.t;
    let kind;
    if (e.mode === 1 || e.mode === 2) {
      kind = 'wheel';
    } else if (st.kind === 'trackpad' && gap < TRACKPAD_STREAM) {
      kind = 'trackpad';
    } else if (st.kind === 'trackpad' && gap < HOLD && Math.abs(e.dy) + Math.abs(e.dx) < NOTCH_MIN) {
      kind = 'trackpad';
    } else {
      const wdy = e.wdy || 0, wdx = e.wdx || 0;
      const whole = Number.isInteger(e.dy) && e.dx === 0;
      const grid = whole && wdy !== 0 && wdy % 120 === 0 && (wdx === 0 || wdx % 120 === 0);
      const bigWhole = whole && Math.abs(e.dy) >= NOTCH_MIN;
      kind = grid || bigWhole ? 'wheel' : 'trackpad';
    }
    st.kind = kind;
    st.t = e.t;
    return kind;
  }

  const api = { state, classify };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else window.graineoWheelKind = api;
})();
