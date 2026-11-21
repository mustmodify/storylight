// The startup gate (#946). The splash is this page's own HTML, and the page has to be on screen at once: the backend opens its catalog and
// starts its services on a worker thread after the window is up, so a command sent while that goes on would reach state that is not there yet.
// Every command but the few that touch no state is held here until the backend says it is ready (`startup_error` answers when the work is done,
// with the fatal error or nothing). Ready: the held commands go, once each, in the order they were sent. Failed: each is refused with that
// error, so nothing waits for ever behind the splash. After that every call goes straight through, with no wait of its own.
(function () {
  "use strict";
  // The commands that need no catalog and no managed state: they run at once.
  const NOW = new Set(["startup_error", "build_info", "quit_app", "splash_done", "splash_shown", "splash_progress", "close_ready"]);

  /// A gate over `raw`, a Tauri `invoke`: { invoke, ready, settle, isOpen }. `settle(err)` is what the backend's answer calls (tests call it too).
  function makeStartupGate(raw) {
    let state = "waiting"; // waiting | open | failed
    let failure = null;
    let held = [];
    let asked = null;
    const settle = (err) => {
      if (state !== "waiting") return;
      failure = err || null;
      state = failure ? "failed" : "open";
      const list = held;
      held = [];
      for (const h of list) {
        if (failure) h.reject(failure);
        else { try { h.resolve(raw(h.cmd, h.args, h.options)); } catch (e) { h.reject(e); } }
      }
    };
    const ask = () => {
      if (!asked) {
        let first;
        try { first = Promise.resolve(raw("startup_error")); } catch (_) { first = Promise.resolve(null); }
        asked = first.catch(() => null).then((err) => { settle(err); return err || null; });
      }
      return asked;
    };
    const invoke = (cmd, args, options) => {
      if (cmd === "startup_error") return ask(); // one question, answered once, for the gate and for the page's own boot
      if (NOW.has(cmd) || state === "open") return raw(cmd, args, options);
      if (state === "failed") return Promise.reject(failure);
      return new Promise((resolve, reject) => held.push({ cmd, args, options, resolve, reject }));
    };
    return { invoke, ready: ask, settle, isOpen: () => state === "open", held: () => held.length };
  }

  window.makeStartupGate = makeStartupGate;
  const core = window.__TAURI__ && window.__TAURI__.core;
  if (core && typeof core.invoke === "function") {
    const gate = makeStartupGate(core.invoke.bind(core));
    window.SLStartup = gate;
    core.invoke = gate.invoke;
    gate.ready(); // ask now: the answer arrives when the backend has finished, and the page opens its gate
  }
})();
