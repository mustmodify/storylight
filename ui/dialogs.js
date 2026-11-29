// The page's native dialogs (#1013): alert and prompt. A native dialog stops the page's thread until it is answered, so the freeze watch
// (bus.js) sees it as a freeze: JW's 4.7 s "freeze" at 11:08:54 on 2026-11-29 was the "Name the new collection" prompt. This wraps the three once, so
// the ~40 call sites need no change: each call is logged as `ui.dialog` "open" before it and "closed" (with how long) after it, and its span is kept so
// a freeze report can say "while a dialog was open". The native call is the same one and its result is returned as it was. Only the KIND is logged,
// never the text: it can name a photo or a collection.
//
// The spans are private to this closure (bookkeeping, not page state); the functions below are the module's whole surface.
const { dialogOverlaps, freezeReport, dialogsUseNative } = (() => {
  // window.confirm is not here: main.js replaces it (the dialog plugin's version answered yes without asking), so it never opens a native dialog.
  const KINDS = ["alert", "prompt"];
  const KEEP = 20; // the last spans; a freeze is reported when it ends, so only recent ones matter
  const spans = []; // { start, end } on the performance.now clock; end is null while the dialog is open
  const native = {};
  for (const k of KINDS) if (typeof window[k] === "function") native[k] = window[k].bind(window);

  const log = (state, kind, ms) => {
    try {
      if (typeof EvLog !== "undefined") EvLog.event("ui.dialog", { ms, extra: { state, kind } });
    } catch (_) {}
  };

  function wrap(kind) {
    return function (...args) {
      const span = { start: performance.now(), end: null };
      spans.push(span);
      if (spans.length > KEEP) spans.shift();
      log("open", kind);
      try {
        return native[kind](...args);
      } finally {
        span.end = performance.now();
        log("closed", kind, Math.round(span.end - span.start));
      }
    };
  }
  // If wrapping fails for any reason the page keeps its native dialogs, unwrapped: a log must never cost a dialog.
  for (const k of KINDS) {
    try {
      if (native[k]) window[k] = wrap(k);
    } catch (_) {
      if (native[k]) try { window[k] = native[k]; } catch (__) {}
    }
  }

  /// Whether a dialog was open at any moment of `startMs`..`endMs` (the performance.now clock, as a long-task entry's startTime and end are).
  const dialogOverlaps = (startMs, endMs) => spans.some((s) => s.start <= endMs && (s.end === null ? performance.now() : s.end) >= startMs);

  /// The `ui.freeze` payload for a long-task entry: how long, when it ended, and whether a dialog was open meanwhile.
  const freezeReport = (e) => ({ ms: Math.round(e.duration), ended_ms: Date.now(), dialog: dialogOverlaps(e.startTime, e.startTime + e.duration) });

  /// A test's stand-in for the native call of `kind` (so a check does not open a real dialog); returns the one it replaces.
  function dialogsUseNative(kind, fn) {
    const was = native[kind];
    native[kind] = fn;
    return was;
  }
  return { dialogOverlaps, freezeReport, dialogsUseNative };
})();
