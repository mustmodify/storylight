// Typing in a text field (#1163). Two things, both fed by the same keydowns and neither changing what a field does:
// - the backend is told keys are arriving (`text_typing`, at most every NOTE_MS), so background GPU work waits (develop_input.rs);
// - how long a keystroke takes to reach the screen is measured, in every build:
//
// Per keystroke the meter keeps only the event's timestamp. The browser's Event Timing record of the same keydown says how long it was to the next
// paint (presentation included, so a busy graphics card shows) and how long it waited before the page's handlers began (a busy page thread shows
// there). It records only interactions of 16 ms or more, so a key with no record counts as 16. Every BUCKET_MS, or shortly after the field loses the
// focus, one `ui.page.keys` event: n, p50 / p95 / max to paint, how many were over 50 ms, the longest wait, how many keys were struck while a
// background graphics job was running (`gpu/background`, background_gpu.rs) with the p95 of those and of the others, how many while the render fill held its queue for the typing, and the screen WORD and mode.
// Never the text, the key or the field.
const { makeKeyMeter, watchTextKeys, makeTypingNote } = (() => {
  const BUCKET_MS = 10000;
  const BLUR_MS = 2000; // after a field loses the focus, so the last keys' records have arrived
  const SETTLE_MS = 2000; // a key younger than this may still get its record: it goes in the next line
  const FLOOR_MS = 16; // the browser's own threshold: a key it says nothing about took no longer
  const SLOW_MS = 50;
  const NOTE_MS = 250; // how often, at most, the backend is told keys are arriving

  const round1 = (x) => Math.round(x * 10) / 10;
  const rank = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(q * sorted.length) - 1))];

  const p95 = (keys) => round1(rank(keys.map((k) => k.ms).sort((a, b) => a - b), 0.95));

  /// `emit({ n, p50, p95, max, over50, wait, busy, p95_busy?, p95_idle?, held, ...where() })`. `now()` is in the events' timebase (performance.now).
  function makeKeyMeter(emit, where, setTimer, clearTimer, now) {
    let keys = []; // { t, ms, wait, busy, held }
    let background = false; // a background graphics job is running
    let holding = false; // the render fill's queue waits for the typing
    let timer = 0;
    let due = 0;

    function arm(ms) {
      const at = now() + ms;
      if (timer && due <= at) return;
      if (timer) clearTimer(timer);
      due = at;
      timer = setTimer(close, ms);
    }

    function close() {
      timer = 0;
      const settled = keys.filter((k) => now() - k.t >= SETTLE_MS);
      keys = keys.filter((k) => now() - k.t < SETTLE_MS);
      if (keys.length) arm(SETTLE_MS);
      if (!settled.length) return;
      const sorted = settled.map((k) => k.ms).sort((a, b) => a - b);
      let where_ = {};
      try {
        where_ = where() || {};
      } catch (_) {}
      const busy = settled.filter((k) => k.busy);
      const idle = settled.filter((k) => !k.busy);
      emit({
        n: settled.length,
        p50: round1(rank(sorted, 0.5)),
        p95: round1(rank(sorted, 0.95)),
        max: round1(sorted[sorted.length - 1]),
        over50: sorted.filter((x) => x > SLOW_MS).length,
        wait: round1(Math.max(...settled.map((k) => k.wait))),
        busy: busy.length,
        ...(busy.length ? { p95_busy: p95(busy) } : {}),
        ...(idle.length ? { p95_idle: p95(idle) } : {}),
        held: settled.filter((k) => k.held).length,
        ...where_,
      });
    }

    return {
      key(t) {
        keys.push({ t, ms: FLOOR_MS, wait: 0, busy: background, held: holding });
        arm(BUCKET_MS);
      },
      /// The browser's record of the keydown that began at `t`: `ms` to the next paint, `wait` before the handlers began.
      slow(t, ms, wait) {
        const k = keys.find((x) => Math.abs(x.t - t) < 1);
        if (!k) return;
        k.ms = Math.max(k.ms, ms);
        k.wait = Math.max(k.wait, wait);
      },
      background(running, held) {
        background = !!running;
        holding = !!held;
      },
      blur() {
        if (keys.length) arm(BLUR_MS);
      },
    };
  }

  const NOT_TEXT = new Set(["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"]);
  const MODIFIERS = new Set(["Shift", "Control", "Alt", "AltGraph", "Meta", "CapsLock"]);
  const isTextField = (el) => !!el && (el.tagName === "TEXTAREA" || el.isContentEditable === true || (el.tagName === "INPUT" && !NOT_TEXT.has(el.type)));

  /// Tell `meter` of every keydown in a text field under `doc`, by its timestamp alone. Capture, so a handler that stops the key does not hide it.
  /// Returns the function that stops watching.
  function watchTextKeys(doc, meter) {
    const down = (e) => {
      if (isTextField(e.target) && !MODIFIERS.has(e.key)) meter.key(e.timeStamp);
    };
    const out = (e) => {
      if (isTextField(e.target)) meter.blur();
    };
    doc.addEventListener("keydown", down, true);
    doc.addEventListener("focusout", out, true);
    return () => {
      doc.removeEventListener("keydown", down, true);
      doc.removeEventListener("focusout", out, true);
    };
  }

  /// The keydowns' timestamps in, `send()` out: at once for the first key, then at most once every NOTE_MS while they go on.
  function makeTypingNote(send) {
    let last = -Infinity;
    return {
      key(t) {
        if (t - last < NOTE_MS) return;
        last = t;
        send();
      },
      blur() {},
    };
  }

  return { makeKeyMeter, watchTextKeys, makeTypingNote };
})();

// Nothing waits on the answer.
watchTextKeys(document, makeTypingNote(() => {
  try {
    window.__TAURI__.core.invoke("text_typing").catch(() => {});
  } catch (_) {} // no backend (a test page without one)
}));

(() => {
  if (typeof PerformanceObserver === "undefined") return;
  const where = () => {
    const s = typeof deriveScreen === "function" ? deriveScreen() : null;
    return s ? { screen: s.screen || null, mode: s.mode || null } : {};
  };
  const emit = (f) => {
    try {
      if (typeof EvLog !== "undefined") {
        const { n, ...extra } = f;
        EvLog.event("page.keys", { n, extra, lazy: true });
      }
    } catch (_) {}
  };
  const meter = makeKeyMeter(emit, where, (f, ms) => window.setTimeout(f, ms), (h) => window.clearTimeout(h), () => performance.now());
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        if (e.name === "keydown") meter.slow(e.startTime, e.duration, e.processingStart - e.startTime);
      }
    }).observe({ type: "event", durationThreshold: 16 });
  } catch (e) {
    return; // this webview has no Event Timing: no measurement, and no line that would read as fast
  }
  watchTextKeys(document, meter);
  if (window.Bus) window.Bus.on("gpu/background", (p) => meter.background(p && p.busy, p && p.held));
})();
