// The page's frame rate, measured (#1018). WebView2 draws everything but Develop's viewport, and its processes are out of reach of our thread
// priorities, so the question "does the page's frame time degrade when the machine is busy, and on which screens?" needs numbers from JW's own
// sessions. This is that measurement and nothing else: no behaviour of the page changes.
//
// Every frame the page ASKS for is timed: `requestAnimationFrame` is wrapped so each callback's own timestamp (the frame's, shared by all the
// callbacks of one frame) goes to a meter. There is no loop of our own, so a screen that is not animating or scrolling requests no frames and
// logs nothing. The meter keeps a bucket of one second; when the bucket closes it says, as one `ui.page.frames` event (EvLog, so it lands in the
// event log beside `develop.frame.rollup` and the health seconds): n frames, the interval between frames p50 / p90 / p99 / max in ms, how many
// intervals were over 33 ms (a missed frame at 30 fps), and the screen WORD and mode on show (never a collection, stack or photo name).
//
// An interval longer than MAX_GAP_MS is not a frame time but a pause between animations: it is not counted. A bucket closes at the first frame
// after its second is over, or by one timer set when the bucket opened (so the last second of an animation is not lost); no frames, no timer.
// A hidden page requests no frames of any worth: nothing is counted then.
//
// The state is private to the meter's closure (bookkeeping, not page state). The meter is made by `makeFrameMeter`, for the checks.
const { makeFrameMeter } = (() => {
  const BUCKET_MS = 1000; // the length of one rollup
  const FLUSH_AFTER_MS = 1100; // when a bucket nobody closed is closed anyway
  const MAX_GAP_MS = 1000; // a longer gap between two frames is idle time, not a frame
  const OVER_MS = 33.4; // an interval longer than this missed a frame at 30 fps

  const round1 = (x) => Math.round(x * 10) / 10;
  /// Nearest rank: the smallest value that at least `q` of the sorted values are at or under.
  const rank = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(q * sorted.length) - 1))];

  /// `emit({ n, p50, p90, p99, max, over33, ...where() })` is called for each closed bucket that has at least one interval. `setTimer`/`clearTimer`
  /// are the page's own (a test passes fakes); `visible()` says whether the page is shown.
  function makeFrameMeter(emit, where, setTimer, clearTimer, visible) {
    let last = null; // the timestamp of the latest frame
    let start = null; // the timestamp the open bucket began at
    let frames = 0;
    let intervals = [];
    let timer = 0;

    function close() {
      if (timer) {
        clearTimer(timer);
        timer = 0;
      }
      if (start !== null && intervals.length) {
        const sorted = intervals.slice().sort((a, b) => a - b);
        let where_ = {};
        try {
          where_ = where() || {};
        } catch (_) {}
        emit({
          n: frames,
          p50: round1(rank(sorted, 0.5)),
          p90: round1(rank(sorted, 0.9)),
          p99: round1(rank(sorted, 0.99)),
          max: round1(sorted[sorted.length - 1]),
          over33: sorted.filter((x) => x > OVER_MS).length,
          ...where_,
        });
      }
      start = null;
      frames = 0;
      intervals = [];
    }

    /// One frame, at `ts` (the frame's own timestamp, ms).
    function frame(ts) {
      if (typeof ts !== "number" || !Number.isFinite(ts)) return;
      if (ts === last) return; // another callback of the frame already counted
      if (!visible()) {
        last = null;
        return;
      }
      if (start !== null && ts - start >= BUCKET_MS) close();
      if (start === null) {
        start = ts;
        timer = setTimer(close, FLUSH_AFTER_MS);
      }
      frames++;
      if (last !== null && ts > last && ts - last <= MAX_GAP_MS) intervals.push(ts - last);
      last = ts;
    }

    return { frame };
  }
  return { makeFrameMeter };
})();

// Installed at load. The wrapper changes nothing a caller can see: the same timestamp, `this` and
// arguments reach the callback, the same id comes back, `cancelAnimationFrame` cancels it; a callback that is not a function goes to the real call.
(() => {
  const real = typeof window.requestAnimationFrame === "function" ? window.requestAnimationFrame.bind(window) : null;
  if (!real) return;
  const where = () => {
    const s = typeof deriveScreen === "function" ? deriveScreen() : null;
    return s ? { screen: s.screen || null, mode: s.mode || null } : {};
  };
  const emit = (f) => {
    try {
      if (typeof EvLog !== "undefined") {
        const { n, ...extra } = f;
        EvLog.event("page.frames", { n, extra });
      }
    } catch (_) {}
  };
  const meter = makeFrameMeter(emit, where, (f, ms) => window.setTimeout(f, ms), (h) => window.clearTimeout(h), () => document.visibilityState !== "hidden");
  window.requestAnimationFrame = function (cb) {
    if (typeof cb !== "function") return real(cb);
    return real(function (ts) {
      try {
        meter.frame(ts);
      } catch (_) {}
      return cb.apply(this, arguments);
    });
  };
})();
