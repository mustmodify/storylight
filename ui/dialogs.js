// The page's alert and prompt (#1013, #1019). A native dialog stops the page's thread until it is answered, so the freeze watch (bus.js) sees
// it as a freeze: JW's 4.7 s "freeze" at 11:08:54 on 2026-11-29 was the "Name the new collection" prompt. So the page has none: `alert(text)` puts
// up one in-page box and returns at once (with a promise that settles when the box is closed, for the few callers that must not go on before it
// is read), and `askName(text, default)` is the prompt's replacement (a promise of the typed text, or null when cancelled). Boxes queue: they are
// shown one at a time, in the order they were asked. The look is the page's existing <dialog class="hdr-undo"> (hdr.js, privacy.js).
//
// This file is the one owner of window.alert (nothing else may override it: load order would decide). The native alert stays only as the fallback
// when no box can be made (no page body yet at startup): it is the same call as before and is still logged and its span kept for the freeze report.
// Each box is logged as `ui.dialog` "open" and "closed" (with how long), by its KIND only, never the text: it can name a photo or a collection.
//
// The state is private to this closure (bookkeeping, not page state); the functions below are the module's whole surface.
const { dialogOverlaps, freezeReport, dialogsUseNative, dialogsBoxOff, askName } = (() => {
  const KEEP = 20; // the last native spans; a freeze is reported when it ends, so only recent ones matter
  const spans = []; // { start, end } on the performance.now clock; end is null while a NATIVE dialog is open
  const native = {};
  if (typeof window.alert === "function") native.alert = window.alert.bind(window);
  let boxOff = false; // a test's switch: no box can be made (as at startup, before the body exists)
  let dlg = null;
  const queue = []; // { kind, text, def, resolve }
  let current = null;

  const log = (state, kind, ms) => {
    try {
      if (typeof EvLog !== "undefined") EvLog.event("ui.dialog", { ms, extra: { state, kind } });
    } catch (_) {}
  };

  function build() {
    if (boxOff || !document.body || typeof document.createElement !== "function") return null;
    if (dlg && dlg.isConnected) return dlg;
    dlg = document.createElement("dialog");
    dlg.id = "say-dialog";
    dlg.className = "hdr-undo";
    // (the one property the existing dialog class lacks: the messages have line breaks)
    dlg.innerHTML =
      '<p id="say-text" style="white-space: pre-wrap; overflow-wrap: anywhere;"></p>' +
      '<input id="say-input" type="text" autocomplete="off" spellcheck="false" hidden style="display: block; width: 100%; box-sizing: border-box; margin-bottom: 12px;">' +
      '<div class="row hdr-undo-buttons"><button class="btn" id="say-cancel" type="button" hidden>Cancel</button><button class="btn primary" id="say-ok" type="button">OK</button></div>';
    document.body.appendChild(dlg);
    return dlg;
  }

  function nativeCall(kind, text) {
    const span = { start: performance.now(), end: null };
    spans.push(span);
    if (spans.length > KEEP) spans.shift();
    log("open", kind);
    try {
      return native[kind](text);
    } finally {
      span.end = performance.now();
      log("closed", kind, Math.round(span.end - span.start));
    }
  }

  function next() {
    if (current || !queue.length) return;
    const box = build();
    const item = queue.shift();
    if (!box) {
      // no box can be made: the native dialog, as before (an alert has nothing to answer; a question gets the native prompt's null)
      let value;
      try {
        if (item.kind === "alert") nativeCall("alert", item.text);
        else value = null;
      } catch (_) {}
      item.resolve(item.kind === "ask" ? value : undefined);
      return next();
    }
    current = item;
    const ask = item.kind === "ask";
    const prior = document.activeElement;
    const t0 = performance.now();
    const text = box.querySelector("#say-text");
    const input = box.querySelector("#say-input");
    const ok = box.querySelector("#say-ok");
    const cancel = box.querySelector("#say-cancel");
    text.textContent = item.text;
    input.hidden = !ask;
    cancel.hidden = !ask;
    input.value = ask ? item.def : "";
    const done = (value) => {
      if (current !== item) return;
      current = null;
      ok.onclick = cancel.onclick = input.onkeydown = box.oncancel = box.onclose = null;
      if (box.open) box.close();
      log("closed", ask ? "prompt" : "alert", Math.round(performance.now() - t0));
      if (prior && prior.isConnected && prior.focus) {
        try { prior.focus(); } catch (_) {}
      }
      item.resolve(value);
      next();
    };
    ok.onclick = () => done(ask ? input.value : undefined);
    cancel.onclick = () => done(null);
    input.onkeydown = (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        done(input.value);
      }
    };
    box.oncancel = (e) => {
      e.preventDefault(); // Escape: closed here, so the answer is ours
      done(ask ? null : undefined);
    };
    // (a close event queued by the box before this one can arrive after this one has opened: the box is open then, and it is not this one's)
    box.onclose = () => {
      if (!box.open) done(ask ? null : undefined);
    };
    log("open", ask ? "prompt" : "alert");
    try {
      box.showModal();
    } catch (_) {
      box.setAttribute("open", "");
    }
    if (ask) {
      input.focus();
      input.select();
    } else {
      ok.focus();
    }
  }

  const enqueue = (kind, text, def) =>
    new Promise((resolve) => {
      queue.push({ kind, text: String(text), def: def == null ? "" : String(def), resolve });
      next();
    });

  /// The page's alert: a box, and a promise that settles when it is closed. Does not stop the page.
  window.alert = (text) => enqueue("alert", text);
  /// The prompt's replacement: the typed text (maybe empty), or null when cancelled.
  const askName = (text, def = "") => enqueue("ask", text, def);

  /// Whether a NATIVE dialog was open at any moment of `startMs`..`endMs` (the performance.now clock, as a long-task entry's startTime and end are).
  const dialogOverlaps = (startMs, endMs) => spans.some((s) => s.start <= endMs && (s.end === null ? performance.now() : s.end) >= startMs);

  /// The `ui.freeze` payload for a long-task entry: how long, when it ended, and whether a native dialog was open meanwhile.
  const freezeReport = (e) => ({ ms: Math.round(e.duration), ended_ms: Date.now(), dialog: dialogOverlaps(e.startTime, e.startTime + e.duration) });

  /// A test's stand-in for the native call of `kind` (so a check does not open a real dialog); returns the one it replaces.
  function dialogsUseNative(kind, fn) {
    const was = native[kind];
    native[kind] = fn;
    return was;
  }
  /// A test's switch: with `true` no box can be made, so the fallback is used.
  function dialogsBoxOff(off) {
    boxOff = !!off;
  }
  return { dialogOverlaps, freezeReport, dialogsUseNative, dialogsBoxOff, askName };
})();
